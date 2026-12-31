//! 按时间范围（all / 30d / 7d）精确裁剪事件时间戳并聚合指标，超长 `extras` 自动按频次截断以保证响应在消息上限内。
use crate::{
    cache::CacheFile,
    inventory::{GROUP_DEFS, GROUP_GEMINI_PLUGIN, SkillEntry},
    parser::Engine,
    paths::{PathEntry, ScanRoots},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const MS_PER_DAY: i64 = 86_400_000;
/// 为外层 JSON Lines 封包（id/result/error/events）预留充足余量，确保始终低于宿主 8 MiB 上限。
pub const SUMMARY_MAX_BYTES: usize = 6 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TimeRange {
    All,
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "7d")]
    Days7,
}

impl TimeRange {
    pub fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("all") {
            "all" | "" => Ok(Self::All),
            "30d" => Ok(Self::Days30),
            "7d" => Ok(Self::Days7),
            other => Err(format!("不支持的时间范围：{other}")),
        }
    }

    pub fn cutoff_ms(self, now_ms: i64) -> Option<i64> {
        match self {
            Self::All => None,
            Self::Days30 => Some(now_ms.saturating_sub(30 * MS_PER_DAY)),
            Self::Days7 => Some(now_ms.saturating_sub(7 * MS_PER_DAY)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryMeta {
    pub range: TimeRange,
    pub total_enabled: usize,
    pub used_enabled: usize,
    pub unused_enabled: usize,
    pub used_rate: f64,
    pub plugin_total: usize,
    pub plugin_unused: usize,
    pub plugin_redundancy_rate: f64,
    pub scanned_sessions: usize,
    pub agy_sessions: usize,
    pub codex_sessions: usize,
    pub claude_sessions: usize,
    pub total_calls: u64,
    pub paths: Vec<PathEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummary {
    pub id: String,
    pub label: String,
    pub total: usize,
    pub used: usize,
    pub unused: usize,
    pub rate: f64,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillRow {
    pub name: String,
    pub group_id: String,
    pub group: String,
    pub source_detail: Option<String>,
    pub sessions: u64,
    pub calls: u64,
    pub agy: u64,
    pub codex: u64,
    pub claude: u64,
    pub agy_calls: u64,
    pub codex_calls: u64,
    pub claude_calls: u64,
    pub maint: u64,
    pub last_used_at: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryResponse {
    pub scanning: bool,
    pub updated_at: Option<String>,
    pub cache_entries: usize,
    pub last_error: Option<String>,
    pub truncated_extras_count: usize,
    pub meta: SummaryMeta,
    pub groups: Vec<GroupSummary>,
    pub rows: Vec<SkillRow>,
    pub extras: Vec<SkillRow>,
}

#[derive(Default)]
struct SkillAccum {
    sessions: u64,
    calls: u64,
    agy: u64,
    codex: u64,
    claude: u64,
    agy_calls: u64,
    codex_calls: u64,
    claude_calls: u64,
    maint: u64,
    last_used_ms: Option<i64>,
}

#[allow(clippy::too_many_arguments)]
pub fn build_summary(
    inventory: &[SkillEntry],
    cache: &CacheFile,
    roots: &ScanRoots,
    range: TimeRange,
    now_ms: i64,
    scanning: bool,
    updated_at: Option<String>,
    last_error: Option<String>,
) -> SummaryResponse {
    let mut summary = build_summary_unbounded(
        inventory, cache, roots, range, now_ms, scanning, updated_at, last_error,
    );
    enforce_response_budget(&mut summary, SUMMARY_MAX_BYTES);
    summary
}

#[allow(clippy::too_many_arguments)]
pub fn build_summary_unbounded(
    inventory: &[SkillEntry],
    cache: &CacheFile,
    roots: &ScanRoots,
    range: TimeRange,
    now_ms: i64,
    scanning: bool,
    updated_at: Option<String>,
    last_error: Option<String>,
) -> SummaryResponse {
    let cutoff = range.cutoff_ms(now_ms);
    let mut scanned_sessions = 0usize;
    let mut agy_sessions = 0usize;
    let mut codex_sessions = 0usize;
    let mut claude_sessions = 0usize;
    let mut stats: BTreeMap<String, SkillAccum> = BTreeMap::new();

    for entry in cache.entries.values() {
        let entry_in_window = match cutoff {
            None => true,
            Some(min_ts) => {
                entry.session_ts_ms >= min_ts
                    || entry.skills.iter().any(|hit| {
                        hit.read_timestamps.iter().any(|&ts| ts >= min_ts)
                            || hit.maint_timestamps.iter().any(|&ts| ts >= min_ts)
                    })
            }
        };
        if !entry_in_window {
            continue;
        }
        scanned_sessions += 1;
        match entry.engine {
            Engine::Agy => agy_sessions += 1,
            Engine::Codex => codex_sessions += 1,
            Engine::Claude => claude_sessions += 1,
        }

        for hit in &entry.skills {
            let mut window_calls = 0u64;
            let mut window_last_read: Option<i64> = None;
            for &ts in &hit.read_timestamps {
                if cutoff.is_none_or(|min_ts| ts >= min_ts) {
                    window_calls = window_calls.saturating_add(1);
                    window_last_read = Some(window_last_read.map_or(ts, |prev| prev.max(ts)));
                }
            }
            let window_has_maint = hit
                .maint_timestamps
                .iter()
                .any(|&ts| cutoff.is_none_or(|min_ts| ts >= min_ts));

            if window_calls == 0 && !window_has_maint {
                continue;
            }

            let acc = stats.entry(hit.skill.clone()).or_default();
            if window_calls > 0 {
                acc.sessions = acc.sessions.saturating_add(1);
                acc.calls = acc.calls.saturating_add(window_calls);
                match entry.engine {
                    Engine::Agy => {
                        acc.agy = acc.agy.saturating_add(1);
                        acc.agy_calls = acc.agy_calls.saturating_add(window_calls);
                    }
                    Engine::Codex => {
                        acc.codex = acc.codex.saturating_add(1);
                        acc.codex_calls = acc.codex_calls.saturating_add(window_calls);
                    }
                    Engine::Claude => {
                        acc.claude = acc.claude.saturating_add(1);
                        acc.claude_calls = acc.claude_calls.saturating_add(window_calls);
                    }
                }
                if let Some(last_read) = window_last_read {
                    acc.last_used_ms = Some(
                        acc.last_used_ms
                            .map_or(last_read, |prev| prev.max(last_read)),
                    );
                }
            }
            if window_has_maint {
                acc.maint = acc.maint.saturating_add(1);
            }
        }
    }

    let mut enabled_names = BTreeSet::new();
    let mut rows = Vec::with_capacity(inventory.len());
    let mut total_calls = 0u64;
    let mut used_enabled = 0usize;
    let mut plugin_total = 0usize;
    let mut plugin_unused = 0usize;

    let mut group_counts: BTreeMap<&str, (usize, usize, u64)> = BTreeMap::new();

    for item in inventory {
        enabled_names.insert(item.name.clone());
        let acc = stats.get(&item.name);
        let sessions = acc.map_or(0, |a| a.sessions);
        let calls = acc.map_or(0, |a| a.calls);
        let maint = acc.map_or(0, |a| a.maint);
        if sessions > 0 {
            used_enabled += 1;
            total_calls = total_calls.saturating_add(calls);
        }
        if item.group_id == GROUP_GEMINI_PLUGIN {
            plugin_total += 1;
            if sessions == 0 {
                plugin_unused += 1;
            }
        }
        let g = group_counts
            .entry(item.group_id.as_str())
            .or_insert((0, 0, 0));
        g.0 += 1;
        if sessions > 0 {
            g.1 += 1;
            g.2 = g.2.saturating_add(calls);
        }

        rows.push(SkillRow {
            name: item.name.clone(),
            group_id: item.group_id.clone(),
            group: item.group.clone(),
            source_detail: item.source_detail.clone(),
            sessions,
            calls,
            agy: acc.map_or(0, |a| a.agy),
            codex: acc.map_or(0, |a| a.codex),
            claude: acc.map_or(0, |a| a.claude),
            agy_calls: acc.map_or(0, |a| a.agy_calls),
            codex_calls: acc.map_or(0, |a| a.codex_calls),
            claude_calls: acc.map_or(0, |a| a.claude_calls),
            maint,
            last_used_at: acc.and_then(|a| a.last_used_ms).and_then(format_iso_utc),
            status: classify_status(sessions, calls, maint).into(),
        });
    }

    rows.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then_with(|| b.calls.cmp(&a.calls))
            .then_with(|| b.maint.cmp(&a.maint))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut extras = Vec::new();
    for (name, acc) in &stats {
        if enabled_names.contains(name) || (acc.sessions == 0 && acc.maint == 0) {
            continue;
        }
        extras.push(SkillRow {
            name: name.clone(),
            group_id: "extra".into(),
            group: "内置/历史".into(),
            source_detail: None,
            sessions: acc.sessions,
            calls: acc.calls,
            agy: acc.agy,
            codex: acc.codex,
            claude: acc.claude,
            agy_calls: acc.agy_calls,
            codex_calls: acc.codex_calls,
            claude_calls: acc.claude_calls,
            maint: acc.maint,
            last_used_at: acc.last_used_ms.and_then(format_iso_utc),
            status: classify_status(acc.sessions, acc.calls, acc.maint).into(),
        });
    }
    extras.sort_by(|a, b| {
        b.sessions
            .cmp(&a.sessions)
            .then_with(|| b.calls.cmp(&a.calls))
            .then_with(|| b.maint.cmp(&a.maint))
            .then_with(|| a.name.cmp(&b.name))
    });

    let groups = GROUP_DEFS
        .iter()
        .filter_map(|&(id, label)| {
            let (total, used, calls) = group_counts.get(id).copied().unwrap_or((0, 0, 0));
            if total == 0 {
                return None;
            }
            Some(GroupSummary {
                id: id.into(),
                label: label.into(),
                total,
                used,
                unused: total.saturating_sub(used),
                rate: pct(used, total),
                calls,
            })
        })
        .collect();

    let total_enabled = inventory.len();
    let unused_enabled = total_enabled.saturating_sub(used_enabled);

    SummaryResponse {
        scanning,
        updated_at,
        cache_entries: cache.entries.len(),
        last_error,
        truncated_extras_count: 0,
        meta: SummaryMeta {
            range,
            total_enabled,
            used_enabled,
            unused_enabled,
            used_rate: pct(used_enabled, total_enabled),
            plugin_total,
            plugin_unused,
            plugin_redundancy_rate: pct(plugin_unused, plugin_total),
            scanned_sessions,
            agy_sessions,
            codex_sessions,
            claude_sessions,
            total_calls,
            paths: roots.path_statuses(),
        },
        groups,
        rows,
        extras,
    }
}

/// 当序列化字节数超过预算时，优先保留 `meta`、`groups` 与全部已启用 `rows`，按频次降序截断 `extras` 并记录省略数。
pub fn enforce_response_budget(summary: &mut SummaryResponse, max_bytes: usize) {
    if summary.extras.is_empty() {
        return;
    }
    let full_len = serde_json::to_vec(summary).map(|v| v.len()).unwrap_or(0);
    if full_len <= max_bytes {
        return;
    }

    let original_extras = std::mem::take(&mut summary.extras);
    let total_extras = original_extras.len();

    // 先测出不含 extras 时的基线体积，再按每项实际 JSON 字节数线性累加，O(N) 一次精确落位。
    summary.truncated_extras_count = total_extras;
    let base_len = serde_json::to_vec(summary).map(|v| v.len()).unwrap_or(0);
    let mut used = base_len;
    let mut kept = Vec::new();
    for item in original_extras {
        let item_len = serde_json::to_vec(&item)
            .map(|v| v.len() + 1)
            .unwrap_or(usize::MAX);
        if used.saturating_add(item_len) > max_bytes {
            break;
        }
        used = used.saturating_add(item_len);
        kept.push(item);
    }

    summary.truncated_extras_count = total_extras.saturating_sub(kept.len());
    summary.extras = kept;

    // 兜底复核：确保最终序列化长度严格 <= max_bytes。
    while !summary.extras.is_empty()
        && serde_json::to_vec(summary)
            .map(|v| v.len())
            .unwrap_or(usize::MAX)
            > max_bytes
    {
        summary.extras.pop();
        summary.truncated_extras_count += 1;
    }
}

pub fn classify_status(sessions: u64, calls: u64, maint: u64) -> &'static str {
    if sessions == 0 {
        if maint > 0 { "maint-only" } else { "unused" }
    } else if sessions >= 10 || calls >= 15 {
        "high"
    } else if sessions >= 3 {
        "normal"
    } else {
        "low"
    }
}

fn pct(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        ((part as f64 / total as f64) * 1000.0).round() / 10.0
    }
}

pub fn format_iso_utc(ms: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(ms).map(|dt| dt.to_rfc3339())
}
