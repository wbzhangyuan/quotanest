//! 菜单栏与小组件共用的最小摘要。
//!
//! 时间、本地零点、阈值与默认窗口 id 全部由宿主经 [`SummaryContext`] 传入：
//! 这里不读时钟、不知道时区、不认识任何 adapter 的命名。展示面只消费这里算好的
//! 整数百分比、等级、过期标记与今日 Token，不再各自判定一遍。

use chrono::{DateTime, Utc};
use quotanest_protocol::models::{QuotaWindow, UsageReport};
use serde::Serialize;

use super::usage_histogram::bucket_total;

/// 读数超过这个秒数没有更新就算过期。所有展示面共用同一个值，
/// 随 [`CompactSummary`] 与运行时状态一起下发，前端与 Swift 不各自写常量。
pub const STALE_AFTER_SECONDS: u64 = 900;

/// 额度行的着色档位：正常、偏低、已用尽。与前端 `quotaLevel` 同一语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum QuotaLevel {
    Ok,
    Low,
    Empty,
}

/// 档位的唯一判定：剩余不高于 0 为已用尽；否则不高于阈值表中最大的那个为偏低；
/// 阈值表为空或最大值不大于 0 时没有「偏低」档。NaN 与任何阈值都不比较，落到正常。
pub fn quota_level(remaining_pct: f64, thresholds: &[f64]) -> QuotaLevel {
    if remaining_pct <= 0.0 {
        return QuotaLevel::Empty;
    }
    let low = thresholds.iter().copied().fold(0.0_f64, f64::max);
    if low > 0.0 && remaining_pct <= low {
        QuotaLevel::Low
    } else {
        QuotaLevel::Ok
    }
}

/// 百分比取整的唯一实现：NaN 视为 0，四舍五入（远离零），夹到 0–100。
pub fn remaining_pct_int(remaining_pct: f64) -> u8 {
    if remaining_pct.is_nan() {
        return 0;
    }
    remaining_pct.round().clamp(0.0, 100.0) as u8
}

/// 不含账号、路径或正文的展示读数；时间使用 epoch 秒。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactWindow {
    pub remaining_pct: f64,
    /// 展示用整数百分比，见 [`remaining_pct_int`]。
    pub remaining_pct_int: u8,
    /// 着色档位，见 [`quota_level`]。
    pub level: QuotaLevel,
    pub observed_at: i64,
    pub reset_at: Option<i64>,
    /// 读数过期：距 `observed_at` 超过 [`STALE_AFTER_SECONDS`]，或该厂商带有 notice。
    pub stale: bool,
}

/// 原生组件与摘要共用同一份额度派生，避免展示面复制阈值与过期规则。
pub fn compact_reading(
    q: &QuotaWindow,
    report: &UsageReport,
    ctx: &SummaryContext<'_>,
) -> CompactWindow {
    CompactWindow {
        remaining_pct: q.remaining_pct,
        remaining_pct_int: remaining_pct_int(q.remaining_pct),
        level: quota_level(q.remaining_pct, ctx.thresholds),
        observed_at: q.observed_at.timestamp(),
        reset_at: q.reset_at.map(|at| at.timestamp()),
        stale: ctx.now.signed_duration_since(q.observed_at).num_seconds()
            > STALE_AFTER_SECONDS as i64
            || report.notices.contains_key(&q.vendor),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactAgent {
    pub short: Option<CompactWindow>,
    pub weekly: Option<CompactWindow>,
    /// Fable 独立周额度；不与通用额度互相回退。
    pub fable_weekly: Option<CompactWindow>,
    /// 该厂商今日 Token：未拿到报告为 None；已采集且当天没有用量为 0。
    pub today_tokens: Option<u64>,
}

impl CompactAgent {
    /// 优先使用所选周期；当前账号只有另一种周期时显示实际可用窗口。
    pub fn menu_window(&self, weekly: bool) -> Option<(&CompactWindow, bool)> {
        if !weekly && let Some(short) = self.short.as_ref() {
            return Some((short, false));
        }
        self.weekly
            .as_ref()
            .map(|window| (window, true))
            .or_else(|| self.short.as_ref().map(|window| (window, false)))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactSummary {
    pub codex: CompactAgent,
    pub claude: CompactAgent,
    /// Antigravity 额度与今日 Token 摘要；报告未到且无额度/今日用量时省略序列化以保持旧消费方兼容。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antigravity: Option<CompactAgent>,
    /// 除 codex / claude / antigravity 外其余厂商的今日 Token 合计；
    /// 报告未到或当日没有其余厂商用量桶时为 `None`，省略序列化以保持旧消费方兼容。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_today_tokens: Option<u64>,
    /// 过期阈值随摘要下发，消费方拿自己的「现在」比较。
    pub stale_after_seconds: u64,
}

/// 宿主传入的判定环境。
#[derive(Debug, Clone, Copy)]
pub struct SummaryContext<'a> {
    /// 判定「过期」用的现在。
    pub now: DateTime<Utc>,
    /// 本机日历「今天」的零点，由宿主按本地时区规则算好；今日 Token 只看桶起点是否不早于它。
    pub today_start: DateTime<Utc>,
    /// 额度等级阈值，与告警共用同一份。
    pub thresholds: &'a [f64],
    /// 各 adapter 声明的默认窗口 id（`vendor:id` 形式），同时长的通用窗口有多个时优先它们。
    pub default_window_ids: &'a [&'a str],
}

/// 某厂商「当前账号」的额度窗口，所有展示面显示哪些窗口的唯一入口：
/// `accountKey` 等于当前账号 key 的窗口，加上 `accountKey` 为空的窗口；
/// 没有当前账号时只取为空的。保持报告顺序，不去重，含按模型细分的窗口。
///
/// **这条规则成立的前提**：报告里窗口与账号成对出现——一次额度读数同时产出两者，
/// 调度器成对写入（见 `AgentState::windows`），启动回填也成对恢复
/// （见 `RetainedQuota`）。前提破了这里就会把合法读数当成别人的删掉，
/// 出过一次事故，见 docs/12。改这条规则前先确认前提还在。
pub fn current_account_quotas<'a>(report: &'a UsageReport, vendor: &str) -> Vec<&'a QuotaWindow> {
    let current = report
        .accounts
        .iter()
        .find(|a| a.vendor == vendor && a.is_current);
    report
        .quotas
        .iter()
        .filter(|q| {
            q.vendor == vendor
                && match (&q.account_key, current) {
                    (Some(key), Some(account)) => key == &account.key,
                    (Some(_), None) => false,
                    (None, _) => true,
                }
        })
        .collect()
}

/// 在当前账号的窗口里取指定时长的通用窗口；同时长有多个时优先 adapter 声明的默认窗口，
/// 再取观测最新的，避免混入额外额度桶。
fn window<'a>(
    report: &'a UsageReport,
    vendor: &str,
    seconds: i64,
    defaults: &[&str],
) -> Option<&'a QuotaWindow> {
    current_account_quotas(report, vendor)
        .into_iter()
        .filter(|q| {
            q.model_family.is_none()
                && q.window_duration
                    .is_some_and(|d| d.num_seconds() == seconds)
        })
        .min_by_key(|q| {
            let default = defaults.contains(&q.id.as_str());
            (!default, std::cmp::Reverse(q.observed_at), &q.id)
        })
}

/// 当前账号可选择的通用额度周期；没有可靠读数时两项均为 false，表示待获取。
pub fn menu_quota_availability(report: &UsageReport, vendor: &str) -> (bool, bool) {
    if report.notices.contains_key(vendor) {
        return (false, false);
    }
    let short = window(report, vendor, 18_000, &[]);
    let weekly = window(report, vendor, 604_800, &[]);
    // 任一通用读数过期时先等待新报告，不能用部分旧读数断言账号只提供一种周期。
    if [short, weekly].into_iter().flatten().any(|q| {
        report
            .generated_at
            .signed_duration_since(q.observed_at)
            .num_seconds()
            > STALE_AFTER_SECONDS as i64
    }) {
        return (false, false);
    }
    (short.is_some(), weekly.is_some())
}

/// 某厂商今日 Token：桶起点不早于本地零点即整桶计入，不设上界；四项互斥计数直接相加。
pub fn today_tokens(report: &UsageReport, vendor: &str, today_start: DateTime<Utc>) -> u64 {
    report
        .usage
        .iter()
        .filter(|b| b.vendor == vendor && b.start >= today_start)
        .map(bucket_total)
        .fold(0_u64, u64::saturating_add)
}

/// 除 codex / claude / antigravity 外其余厂商的今日 Token：报告当日存在这类厂商桶时求和，否则返回 `None`。
fn other_today_tokens(report: &UsageReport, today_start: DateTime<Utc>) -> Option<u64> {
    let mut sum: Option<u64> = None;
    for bucket in report.usage.iter().filter(|b| {
        b.vendor != "codex"
            && b.vendor != "claude"
            && b.vendor != "antigravity"
            && b.start >= today_start
    }) {
        sum = Some(sum.unwrap_or(0_u64).saturating_add(bucket_total(bucket)));
    }
    sum
}

pub fn compact_summary(report: Option<&UsageReport>, ctx: &SummaryContext<'_>) -> CompactSummary {
    let Some(report) = report else {
        return CompactSummary {
            codex: CompactAgent::default(),
            claude: CompactAgent::default(),
            antigravity: None,
            other_today_tokens: None,
            stale_after_seconds: STALE_AFTER_SECONDS,
        };
    };
    let agent = |vendor: &str| {
        let value = |q: &QuotaWindow| compact_reading(q, report, ctx);
        let fable = current_account_quotas(report, vendor)
            .into_iter()
            .filter(|q| {
                q.window_duration
                    .is_some_and(|d| d.num_seconds() == 604_800)
                    && q.model_family.as_deref().is_some_and(|family| {
                        family.eq_ignore_ascii_case("fable")
                            || family.eq_ignore_ascii_case("fable5")
                    })
            })
            .min_by_key(|q| (std::cmp::Reverse(q.observed_at), &q.id));
        let standard = |seconds| window(report, vendor, seconds, ctx.default_window_ids).map(value);
        CompactAgent {
            short: standard(18_000),
            weekly: standard(604_800),
            fable_weekly: fable.map(value),
            today_tokens: Some(today_tokens(report, vendor, ctx.today_start)),
        }
    };
    let has_antigravity = report.quotas.iter().any(|q| q.vendor == "antigravity")
        || report
            .usage
            .iter()
            .any(|b| b.vendor == "antigravity" && b.start >= ctx.today_start);
    CompactSummary {
        codex: agent("codex"),
        claude: agent("claude"),
        antigravity: has_antigravity.then(|| agent("antigravity")),
        other_today_tokens: other_today_tokens(report, ctx.today_start),
        stale_after_seconds: STALE_AFTER_SECONDS,
    }
}
