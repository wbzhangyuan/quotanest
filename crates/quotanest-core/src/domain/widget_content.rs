//! 可配置组件的筛选与聚合；账号标识只用于输入，不进入展示结果。

use super::compact_summary::{
    CompactWindow, SummaryContext, compact_reading, current_account_quotas,
};
use super::quota::is_usage_share_window;
use quotanest_protocol::models::UsageReport;
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetContent {
    pub short: Option<CompactWindow>,
    pub weekly: Option<CompactWindow>,
    pub tokens: Option<TokenTotals>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenTotals {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
}

pub fn widget_content(
    report: Option<&UsageReport>,
    ctx: &SummaryContext<'_>,
    vendor: &str,
    account: Option<&str>,
    quota_model: Option<&str>,
    token_model: Option<&str>,
) -> WidgetContent {
    let Some(report) = report else {
        return WidgetContent::default();
    };
    // 固定账号严格匹配，绝不回退到未归属窗口或其他账号。
    let windows: Vec<_> = if let Some(account) = account {
        report
            .quotas
            .iter()
            .filter(|q| q.vendor == vendor && q.account_key.as_deref() == Some(account))
            .collect()
    } else {
        current_account_quotas(report, vendor)
    };
    let select = |seconds| {
        windows
            .iter()
            .copied()
            .filter(|q| {
                !is_usage_share_window(q)
                    && q.model_family.as_deref() == quota_model
                    && q.window_duration
                        .is_some_and(|d| d.num_seconds() == seconds)
            })
            .min_by_key(|q| {
                (
                    !ctx.default_window_ids.contains(&q.id.as_str()),
                    std::cmp::Reverse(q.observed_at),
                    &q.id,
                )
            })
            .map(|q| compact_reading(q, report, ctx))
    };
    let mut tokens = TokenTotals::default();
    for bucket in report.usage.iter().filter(|b| {
        b.vendor == vendor
            && b.start >= ctx.today_start
            && token_model.is_none_or(|model| b.model == model)
    }) {
        tokens.input = tokens.input.saturating_add(bucket.input);
        tokens.output = tokens.output.saturating_add(bucket.output);
        tokens.cache_read = tokens.cache_read.saturating_add(bucket.cache_read);
        tokens.cache_write = tokens.cache_write.saturating_add(bucket.cache_write);
    }
    tokens.total = tokens
        .input
        .saturating_add(tokens.output)
        .saturating_add(tokens.cache_read)
        .saturating_add(tokens.cache_write);
    WidgetContent {
        short: select(18_000),
        weekly: select(604_800),
        tokens: Some(tokens),
    }
}
