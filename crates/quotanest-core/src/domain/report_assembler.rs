//! 报告组装：把各 Agent 的最新活动切片和最新额度读数合成一份 [`UsageReport`]。
//!
//! 纯函数，不做 IO，也不调 `Utc::now()`；时间一律由调用方传入。规则见
//! docs/05-server-architecture.md 的「报告组装」一节：某个 Agent 的额度读取失败时
//! 保留上次成功值和它的观测时间，`notices` 里说明原因；任一 Agent 缺失或失败
//! 只影响它自己那一格，不牵连别的 Agent。

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_protocol::{AccountInfo, QuotaWindow, Session, TokenBucket, Turn, UsageReport};

use super::activity::ActivitySnapshot;
use super::quota::{QuotaError, QuotaErrorKind};

/// 一个 Agent 交给报告组装的全部材料，即 [`assemble_report`] 的输入单位。
///
/// 每个 Agent 一份切片，彼此独立：一个切片里某个字段缺失或代表失败，
/// 不影响其它切片的组装结果。
///
/// 只 `derive(PartialEq)` 不 `derive(Eq, Hash)`：`QuotaWindow.remaining_pct`
/// 是 `f64`，浮点没有全等与哈希，这个类型因此进不了集合的键。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AgentSlice {
    /// 该切片所属的 Agent 厂商，与协议模型的 `vendor` 字段一致。
    pub vendor: String,

    /// 这一轮状态机快照，为 `None` 表示该 Agent 没有活动能力，或本轮还没读到。
    pub activity: Option<ActivitySnapshot>,

    /// 最近一次成功归一化的额度窗口。
    ///
    /// 窗口自带 `observed_at`，就是「上次成功值及其观测时间」；额度读取失败时
    /// 这里仍然是上一次成功的结果，不清空。从未成功读取过则为空列表。
    pub quotas: Vec<QuotaWindow>,

    /// 最近一次额度读取失败的原因；成功时为 `None`。
    pub quota_error: Option<QuotaError>,

    /// 该 Agent 当前登录的账号；未登录或未知时为 `None`。
    pub account: Option<AccountInfo>,
}

impl AgentSlice {
    /// 只有 vendor、其余全空的切片；配结构体更新语法用：
    /// `AgentSlice { quotas: vec![w], ..AgentSlice::new("Claude") }`。
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            ..Self::default()
        }
    }
}

/// 把一次 [`QuotaError`] 翻译成给 UI 看的中文说明。
///
/// 五种 [`QuotaErrorKind`] 各有一条互不相同的文案；`detail` 非空时追加在中文全角
/// 括号里补充细节。vendor 名不写进文案：`UsageReport.notices` 的键已经是 vendor，
/// 不需要重复。
pub fn quota_notice_text(error: &QuotaError) -> String {
    let base = match error.kind {
        QuotaErrorKind::NotInstalled => "未安装客户端",
        QuotaErrorKind::NotLoggedIn => "未登录",
        QuotaErrorKind::NoPlanQuota => "当前套餐没有额度信息",
        QuotaErrorKind::EngineFailed => "额度读取失败",
        QuotaErrorKind::Timeout => "额度读取超时",
    };
    match error.detail.as_deref() {
        Some(detail) if !detail.is_empty() => format!("{base}（{detail}）"),
        _ => base.to_string(),
    }
}

/// 把各 Agent 的切片合成一份 [`UsageReport`]。
///
/// - `now`：本次组装的时间，写入 `UsageReport.generated_at`。
/// - `history`：会话保留期，早于 `now - history` 的会话会被丢弃，它们的回合也随之丢弃。
/// - `slices`：各 Agent 的材料，顺序决定 `quotas`、`accounts` 的拼接顺序。
/// - `token_buckets`：调用方从账本取好的桶（用量范围独立于会话保留期），
///   这里原样透传，不再过滤也不再排序。
///
/// 前置假设：每个切片的 `activity.turns` 每会话至多一条（[`ActivitySnapshot`]
/// 的契约是「有回合的会话的最新那个回合」）。若调用方违反，同一会话只保留
/// 输入里最后出现的那条，不按 `observed_at` 挑。
///
/// `notices` 是 `BTreeMap`，键按字典序输出。JSON 对象成员序没有语义，
/// 客户端也只当 Map 读，所以这里只求可复现。
///
/// 纯函数：不读时钟、不做 IO。
pub fn assemble_report(
    now: DateTime<Utc>,
    history: TimeDelta,
    slices: &[AgentSlice],
    token_buckets: Vec<TokenBucket>,
) -> UsageReport {
    let generated_at = now;
    let cutoff = generated_at - history;

    // 先合并全部会话，按活动时间降序排列；last_activity_at 相同时按
    // vendor、id 兜底比较，保证排序全序、结果可复现。
    let mut sessions: Vec<Session> = slices
        .iter()
        .filter_map(|slice| slice.activity.as_ref())
        .flat_map(|activity| activity.sessions.iter())
        // 左闭区间：恰好落在边界上的会话保留，只丢严格早于 cutoff 的。
        .filter(|session| session.last_activity_at >= cutoff)
        .cloned()
        .collect();
    sessions.sort_by(|a, b| {
        b.last_activity_at
            .cmp(&a.last_activity_at)
            .then_with(|| a.vendor.cmp(&b.vendor))
            .then_with(|| a.id.cmp(&b.id))
    });

    // 回合顺序要跟着它所属会话的顺序走：先按会话顺序建索引，再把各切片的
    // 回合放进对应的桶里，最后按会话顺序拼接输出。会话 id 只保证 vendor 内
    // 唯一（见协议 `Session` 的注释），跨厂商可能同名，所以索引键要带 vendor，
    // 否则一个 Agent 的回合会串到别的 Agent 那一格。
    let session_order: HashMap<(&str, &str), usize> = sessions
        .iter()
        .enumerate()
        .map(|(index, session)| ((session.vendor.as_str(), session.id.as_str()), index))
        .collect();
    let mut turns_by_session: Vec<Option<&Turn>> = vec![None; sessions.len()];
    for slice in slices {
        let Some(activity) = slice.activity.as_ref() else {
            continue;
        };
        for turn in &activity.turns {
            // 回合所属的会话没有保留下来（要么被 history 裁掉，要么本来就没有
            // 对应的 SessionMeta），这条回合就没有落脚点，丢弃。
            // 命中同一格时后写覆盖先写，即保留输入里最后出现的那条。
            let key = (turn.vendor.as_str(), turn.session_id.as_str());
            if let Some(&index) = session_order.get(&key) {
                turns_by_session[index] = Some(turn);
            }
        }
    }
    let turns: Vec<Turn> = turns_by_session.into_iter().flatten().cloned().collect();

    let mut quotas: Vec<QuotaWindow> = Vec::new();
    let mut accounts: Vec<AccountInfo> = Vec::new();
    let mut notices: BTreeMap<String, String> = BTreeMap::new();
    for slice in slices {
        quotas.extend(slice.quotas.iter().cloned());
        if let Some(account) = slice.account.as_ref() {
            accounts.push(account.clone());
        }
        if let Some(error) = slice.quota_error.as_ref() {
            notices.insert(slice.vendor.clone(), quota_notice_text(error));
        }
    }

    UsageReport {
        accounts,
        quotas,
        sessions,
        turns,
        usage: token_buckets,
        notices,
        ..UsageReport::empty(generated_at)
    }
}
