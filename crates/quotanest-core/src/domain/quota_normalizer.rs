//! 额度归一化：把 adapter 给的原始读数（[`QuotaReading`]）翻译成出口模型
//! ——[`QuotaWindow`] 行、[`QuotaSample`] 历史点和 [`AccountInfo`]。
//!
//! 规则出自 docs/05-server-architecture.md 的「额度归一化」段：剩余百分比夹在
//! 0 到 100；窗口 id 固定为 `<vendor>:<adapter 的窗口 id>`，换账号不换 id；
//! 账号原始标识经服务端密钥 HMAC-SHA256 后才允许离开领域层；作用域用
//! `model_family` 字段显式表达；行按「会话窗口、周窗口、按模型的周窗口」排序。
//!
//! 本文件是纯函数：不读时钟、不做 IO，同输入必定同输出。

use std::cmp::Ordering;

use chrono::TimeDelta;
use hmac::{Hmac, Mac};
use quotanest_protocol::{AccountInfo, QuotaWindow};
use sha2::Sha256;

use super::quota::{
    QuotaReading, QuotaSample, RawWindow, USAGE_SHARE_MODEL_FAMILY_PREFIX,
    is_usage_share_model_family, is_usage_share_window, sample_window_id,
};

/// 一次归一化的全部产物。
///
/// 三个字段都由 [`normalize_quota`] 构造，调用方只读不改。含 `f64` 字段，
/// 所以只 `derive(PartialEq)`，没有 `Eq` / `Hash`。
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedQuota {
    /// 归一化后的额度窗口行，已按「会话窗口、周窗口、按模型的周窗口」排好序。
    pub windows: Vec<QuotaWindow>,

    /// 与 [`NormalizedQuota::windows`] 一一对应、顺序相同的历史采样点，交给 Store 落库。
    pub samples: Vec<QuotaSample>,

    /// 本次读数对应的账号；读数里没有账号原始标识时为 `None`。
    pub account: Option<AccountInfo>,
}

/// 把一次原始读数归一化成出口模型。
///
/// - `vendor`：厂商 id，原样用作 [`QuotaWindow::vendor`] 和窗口 id 前缀；
///   调用方负责传小写（与 `AgentInfo::id` 一致），本函数不改大小写。
/// - `reading`：adapter 读到的原始读数。
/// - `secret`：服务端密钥，用来对 [`QuotaReading::account_id`] 做 HMAC-SHA256。
///   换密钥会让 account_key 整体改变（等价于换了一批窗口），所以它应当在
///   服务端生命周期内保持稳定。
///
/// 注意：[`QuotaReading::plan`] 与 [`QuotaReading::account_email`] 只在有
/// [`QuotaReading::account_id`] 时才随 [`AccountInfo`] 出口——它们是挂在账号上的，
/// 没有账号就没有地方放，此时一并丢弃。这是刻意的取舍，不是遗漏。
///
/// [`QuotaReading::account_email`] 原样进 [`AccountInfo::email`]，HMAC 只对
/// `account_id` 做。
pub fn normalize_quota(vendor: &str, reading: &QuotaReading, secret: &str) -> NormalizedQuota {
    // 时间由类型保证是 UTC，这里不需要再转一次。
    let observed_at = reading.observed_at;
    // account_id 为空串时同样视为「没有账号」：空串 HMAC 出来是个合法摘要，
    // 会凭空造出一个不存在的账号。
    let account_key = match reading.account_id.as_deref() {
        None | Some("") => None,
        Some(account_id) => Some(account_key_hmac(secret, account_id)),
    };

    let mut windows = Vec::<QuotaWindow>::new();
    for raw in &reading.windows {
        // used_percent 为 NaN 说明 adapter 没算出这个窗口（典型是 used / limit 里
        // limit 为 0）。NaN 与任何数比较都是 false，夹取拦不住它，会把 NaN 带进
        // remaining_pct 并让告警同时「跨过」所有阈值。没有读数就没有这个窗口：整条
        // 丢弃，不出采样、不出告警，只影响它自己那一行。adapter 该报 NoPlanQuota。
        if raw.used_percent.is_nan() {
            continue;
        }
        windows.push(QuotaWindow {
            // 窗口 id 带厂商前缀且不含账号：换账号时客户端的行设置不会漂移。
            id: format!("{vendor}:{}", raw.id),
            vendor: vendor.to_string(),
            label: label(raw),
            remaining_pct: remaining_pct(raw.used_percent),
            observed_at,
            reset_at: raw.resets_at,
            window_duration: raw.window_duration,
            account_key: account_key.clone(),
            model_family: raw.scope.model_family.clone(),
        });
    }

    windows.sort_by(compare_windows);

    let samples = windows
        .iter()
        .filter(|window| !is_usage_share_window(window))
        .map(|window| QuotaSample {
            window_id: sample_window_id(&window.id, account_key.as_deref()),
            vendor: window.vendor.clone(),
            remaining_pct: window.remaining_pct,
            observed_at: window.observed_at,
            reset_at: window.reset_at,
        })
        .collect();

    let account = account_key.map(|key| AccountInfo {
        vendor: vendor.to_string(),
        key,
        plan: reading.plan.clone(),
        // 邮箱原样透传，不做 HMAC：它是展示值，不是账号标识。
        email: reading.account_email.clone(),
        observed_at,
        // 第一版每个厂商只报当前账号，is_current 恒为 true；留着字段是为了
        // 以后能把换掉的账号留作最后一次读数。
        is_current: true,
    });

    NormalizedQuota {
        windows,
        samples,
        account,
    }
}

/// 由已用百分比算剩余百分比，并夹在 0 到 100 之间。
///
/// adapter 给的 used_percent 可能越界（负数、超过 100），出口模型约定
/// remaining_pct 一定在 0 到 100，所以在这里一次性夹住。写成两条显式分支而不是
/// `f64::clamp`：`clamp` 在任一参数为 NaN 时的行为与直觉不同，显式分支才看得清。
/// NaN 夹不住，已在调用方整条丢弃，不会走到这里；
/// 正负无穷能夹住（`+∞` 已用 → 剩余 0，`-∞` 已用 → 剩余 100）。
fn remaining_pct(used_percent: f64) -> f64 {
    let remaining = 100.0 - used_percent;
    if remaining < 0.0 {
        return 0.0;
    }
    if remaining > 100.0 {
        return 100.0;
    }
    remaining
}

/// 用 `secret` 对 `value` 做 HMAC-SHA256，返回小写十六进制字符串。
///
/// 密钥与消息都按 UTF-8 编码，输出小写十六进制。HMAC 比无密钥 SHA-256 严格，
/// 代价是标识与本服务端绑定，两台服务端的数据合不到一起。
///
/// **这个摘要进持久化的键**：报告里的 `accountKey`、采样 `windowId`、
/// 告警的已宣布键全由它派生，算法一变，已有存档里的键就整片认不出来。
/// 公开这一层是为了让固定向量能直接钉住它——空密钥、中文这类边界值
/// 从 [`normalize_quota`] 走不到。
pub fn account_key_hmac(secret: &str, value: &str) -> String {
    // HMAC 接受任意长度的密钥（含空密钥），这里不会失败。
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
        .expect("HMAC-SHA256 接受任意长度的密钥");
    mac.update(value.as_bytes());
    mac.finalize()
        .into_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 生成窗口的中文展示名。
///
/// 时长部分：恰好 7 天用「每周」；整天数用 `<N> 天`；整小时数（含不足一天）用
/// `<N> 小时`，不足一天又不是整小时的用 `<N> 分钟`；不足一小时的用 `<N> 分钟`。
/// 这样 36 小时不会和 1 天撞名、90 分钟不会和 1 小时撞名——展示名同时是告警
/// 事件的标题，撞名的两个窗口在 HUD 上分不开。adapter 没给时长时退回用它
/// 自己的窗口 id 原样展示（至少不会骗人）。当前两家 adapter 只会给 5 小时、
/// 7 天、30 天，其余分支是防御。
/// 作用域部分：限定某个模型时追加 ` · <模型名>`，例如「每周 · Opus」。
fn label(raw: &RawWindow) -> String {
    let one_hour = TimeDelta::hours(1);
    let one_day = TimeDelta::days(1);
    let one_week = TimeDelta::days(7);

    let base = match raw.window_duration {
        None => raw.id.clone(),
        Some(duration) if duration == one_week => "每周".to_string(),
        Some(duration) if duration >= one_day && duration.num_minutes() % (24 * 60) == 0 => {
            format!("{} 天", duration.num_days())
        }
        Some(duration) if duration >= one_hour && duration.num_minutes() % 60 == 0 => {
            format!("{} 小时", duration.num_hours())
        }
        Some(duration) => format!("{} 分钟", duration.num_minutes()),
    };

    let scope = &raw.scope;
    match &scope.model_family {
        // 全部模型的窗口不写作用域。
        None => base,
        // 模型已用占比拆分直接展示模型名，避免拼出无意义的窗口 id 前缀。
        Some(family) if is_usage_share_model_family(Some(family.as_str())) => scope
            .model_display_name
            .as_deref()
            .unwrap_or_else(|| family.trim_start_matches(USAGE_SHARE_MODEL_FAMILY_PREFIX))
            .to_string(),
        // 没有展示名就退回模型家族小写名，总比不写作用域强。
        Some(family) => {
            let name = scope.model_display_name.as_deref().unwrap_or(family);
            format!("{base} · {name}")
        }
    }
}

/// 窗口排序：先全部模型的窗口，再按模型的窗口，最后模型已用占比拆分；
/// 常规窗口同组内时长升序（时长未知的排最后），已用占比拆分按占比降序
/// （`remaining_pct` 升序）；完全相同时按 id 字典序，保证排序结果稳定、可测。
fn compare_windows(a: &QuotaWindow, b: &QuotaWindow) -> Ordering {
    // 第一维：作用域。全部模型（0）排在按模型窗口（1）之前，已用占比拆分（2）沉在末尾。
    let scope_rank = |window: &QuotaWindow| match window.model_family.as_deref() {
        None => 0_u8,
        Some(family) if is_usage_share_model_family(Some(family)) => 2_u8,
        Some(_) => 1_u8,
    };
    let rank_a = scope_rank(a);
    let rank_b = scope_rank(b);
    rank_a
        .cmp(&rank_b)
        .then_with(|| {
            if rank_a == 2 {
                // 已用占比 = 100 - remaining_pct，按 remaining_pct 升序即占比降序。
                a.remaining_pct.total_cmp(&b.remaining_pct)
            } else {
                // 第二维：时长升序，短窗口（会话窗口）在前、长窗口（周窗口）在后；
                // 时长未知的没法比较，一律沉到本组最后。
                match (a.window_duration, b.window_duration) {
                    (None, Some(_)) => Ordering::Greater,
                    (Some(_), None) => Ordering::Less,
                    (Some(da), Some(db)) => da.cmp(&db),
                    (None, None) => Ordering::Equal,
                }
            }
        })
        // 第三维：id 字典序。排序本身稳定与否不重要，用一个总序做兜底，
        // 同一份输入永远得到同一个顺序。
        .then_with(|| a.id.cmp(&b.id))
}
