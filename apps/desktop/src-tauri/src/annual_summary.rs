//! 年度 Token 汇总聚合：只读已去重账本事件并输出脱敏统计指标，不暴露路径、正文或原始会话 ID。

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use quotanest_collector::outlets::lan::SanitizedUsageEvent;
use quotanest_core::domain::UsageEvent;
use serde::Serialize;
use ts_rs::TS;

use crate::lan_peers::{AnnualPeerStatus, PeerAnnualFetch, PeerPages};
use quotanest_collector::store::sqlite_store::SqliteStore;

/// 允许查询的最小与最大年份。
pub const MIN_ANNUAL_YEAR: i32 = 1970;
pub const MAX_ANNUAL_YEAR: i32 = 2100;

/// 相邻两次事件间隔不超过 30 分钟视为同一连续专注段。
const FOCUS_GAP_MICROS: i64 = 30 * 60 * 1_000_000;

/// 单日凌晨 00:00–05:59 内至少 4 个不同小时段活跃，或单次专注跨越凌晨达 4 小时计为通宵。
const ALL_NIGHTER_MIN_HOURS: u32 = 4;

/// 年度按来源聚合的 Token 统计。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualVendorUsage {
    pub vendor: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
}

/// 年度按（来源, 模型）聚合的 Token 统计，供前端按 cc-switch 价目估算成本与 Top 模型展示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualModelUsage {
    pub vendor: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
}

/// 年度单日 Token 汇总，仅含活跃自然日（按应用时区归属）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualDailyUsage {
    pub day: String,
    pub total_tokens: u64,
}

/// 年度按自然月（1–12）与模型聚合的 Token 统计，供前端绘制各月主力模型占比演进。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualMonthlyModelUsage {
    pub month: u8,
    pub model: String,
    pub total_tokens: u64,
}

/// 单个自然年的脱敏聚合统计包。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualUsageSummary {
    pub year: i32,
    pub time_zone: String,
    pub available_years: Vec<i32>,
    pub first_day: Option<String>,
    pub last_day: Option<String>,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total_tokens: u64,
    pub active_days: u32,
    pub longest_streak_days: u32,
    pub session_count: u64,
    pub turn_count: u64,
    pub late_night_share_pct: f64,
    pub peak_hour: Option<u8>,
    pub hourly_tokens: Vec<u64>,
    pub all_nighter_count: u32,
    pub longest_late_night_streak: u32,
    pub longest_focus_minutes: u32,
    pub longest_focus_start: Option<String>,
    pub longest_focus_end: Option<String>,
    pub peak_day: Option<String>,
    pub peak_day_tokens: u64,
    pub vendors: Vec<AnnualVendorUsage>,
    pub models: Vec<AnnualModelUsage>,
    pub daily: Vec<AnnualDailyUsage>,
    pub monthly_models: Vec<AnnualMonthlyModelUsage>,
    /// 本次参与汇总的设备总数（本机 1 + 成功合并数据的远端设备数）。
    pub merged_device_count: u32,
    /// 各已启用局域网远端设备的同步状态。
    pub peer_statuses: Vec<AnnualPeerStatus>,
    /// 本机当前操作系统用户名，供前端署名框默认回填（用户仍可手动改写或清空）。
    pub default_handle: Option<String>,
}

/// 读取当前本机操作系统用户名（兼容 macOS/Linux `USER` 与 Windows `USERNAME`）。
pub fn current_os_username() -> Option<String> {
    let raw = std::env::var("USER")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var("USERNAME")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(24).collect())
}

/// 年度查询的修订号感知返回，复用与 `UsageHistoryResponse` 一致的令牌协议。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum UsageAnnualResponse {
    Unchanged {
        revision: String,
    },
    Changed {
        revision: String,
        summary: Box<AnnualUsageSummary>,
    },
}

pub fn resolve_usage_annual(
    known_revision: Option<&str>,
    revision: String,
    compute: impl FnOnce() -> AnnualUsageSummary,
) -> UsageAnnualResponse {
    if known_revision == Some(revision.as_str()) {
        UsageAnnualResponse::Unchanged { revision }
    } else {
        UsageAnnualResponse::Changed {
            revision,
            summary: Box::new(compute()),
        }
    }
}

/// 校验并解析目标时区，同时返回稳定可读的展示名。
pub fn resolve_time_zone(time_zone: Option<&str>) -> Result<(TimeZone, String), String> {
    match time_zone.map(str::trim).filter(|value| !value.is_empty()) {
        Some(name) => {
            let zone = TimeZone::get(name).map_err(|_| format!("不支持的时区：{name}"))?;
            Ok((zone, name.to_string()))
        }
        None => {
            let zone = TimeZone::system();
            let label = zone.iana_name().unwrap_or("Local").to_string();
            Ok((zone, label))
        }
    }
}

/// 计算指定年份在目标时区下的左闭右开 UTC 时间边界 `[YYYY-01-01 00:00, (YYYY+1)-01-01 00:00)`。
pub fn year_bounds_utc(
    year: i32,
    time_zone: Option<&str>,
) -> Result<(DateTime<Utc>, DateTime<Utc>, TimeZone, String), String> {
    if !(MIN_ANNUAL_YEAR..=MAX_ANNUAL_YEAR).contains(&year) {
        return Err(format!(
            "年份需在 {MIN_ANNUAL_YEAR} 至 {MAX_ANNUAL_YEAR} 之间"
        ));
    }
    let (zone, label) = resolve_time_zone(time_zone)?;
    let start_date = Date::constant(year as i16, 1, 1);
    let end_date = Date::constant((year + 1) as i16, 1, 1);
    let start_ts = start_date
        .to_zoned(zone.clone())
        .map_err(|_| "无法计算年度起始边界".to_string())?
        .timestamp();
    let end_ts = end_date
        .to_zoned(zone.clone())
        .map_err(|_| "无法计算年度结束边界".to_string())?
        .timestamp();
    let start = DateTime::from_timestamp(start_ts.as_second(), 0)
        .ok_or_else(|| "年度起始时间超出范围".to_string())?;
    let end = DateTime::from_timestamp(end_ts.as_second(), 0)
        .ok_or_else(|| "年度结束时间超出范围".to_string())?;
    Ok((start, end, zone, label))
}

/// 根据账本最早与最晚事件边界生成可选年份列表（降序，始终包含当前请求年份）。
pub fn available_years_from_bounds(
    bounds: Option<(DateTime<Utc>, DateTime<Utc>)>,
    zone: &TimeZone,
    selected_year: i32,
) -> Vec<i32> {
    let mut years = BTreeSet::new();
    years.insert(selected_year);
    if let Some((lo, hi)) = bounds
        && let Ok(lo_ts) = Timestamp::from_microsecond(lo.timestamp_micros())
        && let Ok(hi_ts) = Timestamp::from_microsecond(hi.timestamp_micros())
    {
        let y1 = i32::from(lo_ts.to_zoned(zone.clone()).year());
        let y2 = i32::from(hi_ts.to_zoned(zone.clone()).year());
        let start = y1.clamp(MIN_ANNUAL_YEAR, MAX_ANNUAL_YEAR);
        let end = y2.clamp(MIN_ANNUAL_YEAR, MAX_ANNUAL_YEAR);
        if start <= end {
            for y in start..=end {
                years.insert(y);
            }
        }
    }
    years.into_iter().rev().collect()
}

/// 将本机与多台远端设备的时间边界合并为一个总跨度。
pub fn merge_time_bounds(
    bounds: impl IntoIterator<Item = Option<(DateTime<Utc>, DateTime<Utc>)>>,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let mut min_at: Option<DateTime<Utc>> = None;
    let mut max_at: Option<DateTime<Utc>> = None;
    for item in bounds.into_iter().flatten() {
        min_at = Some(match min_at {
            Some(prev) => prev.min(item.0),
            None => item.0,
        });
        max_at = Some(match max_at {
            Some(prev) => prev.max(item.1),
            None => item.1,
        });
    }
    min_at.zip(max_at)
}

fn sanitized_total(event: &SanitizedUsageEvent) -> u64 {
    event
        .i
        .saturating_add(event.o)
        .saturating_add(event.r)
        .saturating_add(event.w)
}

/// 将本机事件与远端脱敏事件按 `(vendor, key_hash)` 幂等合并；同键保留总 Token 更大的一份。
pub fn merge_sanitized_events(
    local: &[UsageEvent],
    remotes: &[&[SanitizedUsageEvent]],
) -> Vec<SanitizedUsageEvent> {
    let mut dedup: BTreeMap<(String, String), SanitizedUsageEvent> = BTreeMap::new();

    for event in local {
        let item = SanitizedUsageEvent::from(event);
        let key = (item.v.clone(), item.k.clone());
        match dedup.get_mut(&key) {
            Some(existing) => {
                if sanitized_total(&item) > sanitized_total(existing) {
                    let preserved_session = existing.s.clone().or(item.s);
                    *existing = SanitizedUsageEvent {
                        s: preserved_session,
                        ..item
                    };
                } else if existing.s.is_none() && item.s.is_some() {
                    existing.s = item.s;
                }
            }
            None => {
                dedup.insert(key, item);
            }
        }
    }

    for batch in remotes {
        for item in *batch {
            let key = (item.v.clone(), item.k.clone());
            match dedup.get_mut(&key) {
                Some(existing) => {
                    if sanitized_total(item) > sanitized_total(existing) {
                        let preserved_session = existing.s.clone().or_else(|| item.s.clone());
                        *existing = SanitizedUsageEvent {
                            s: preserved_session,
                            ..item.clone()
                        };
                    } else if existing.s.is_none() && item.s.is_some() {
                        existing.s = item.s.clone();
                    }
                }
                None => {
                    dedup.insert(key, item.clone());
                }
            }
        }
    }

    dedup.into_values().collect()
}

/// 按目标年份与时区聚合单机账本事件为年度总结统计包。
pub fn aggregate_annual_usage(
    year: i32,
    zone: &TimeZone,
    time_zone_label: String,
    available_years: Vec<i32>,
    events: &[UsageEvent],
    allowed_vendors: Option<&[String]>,
) -> AnnualUsageSummary {
    let merged = merge_sanitized_events(events, &[]);
    aggregate_annual_sanitized(
        year,
        zone,
        time_zone_label,
        available_years,
        &merged,
        allowed_vendors,
        1,
        Vec::new(),
    )
}

/// 按目标年份与时区聚合已去重合并的多设备脱敏事件包。
#[allow(clippy::too_many_arguments)]
pub fn aggregate_annual_sanitized(
    year: i32,
    zone: &TimeZone,
    time_zone_label: String,
    available_years: Vec<i32>,
    events: &[SanitizedUsageEvent],
    allowed_vendors: Option<&[String]>,
    merged_device_count: u32,
    peer_statuses: Vec<AnnualPeerStatus>,
) -> AnnualUsageSummary {
    let mut stats = AnnualStats::default();
    stats.extend(year, zone, allowed_vendors, events);
    stats.summary(
        year,
        time_zone_label,
        available_years,
        merged_device_count,
        peer_statuses,
    )
}

#[derive(Default)]
struct TokenTotals {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    total: u64,
}

#[derive(Default)]
struct AnnualStats {
    input_sum: u64,
    output_sum: u64,
    cache_read_sum: u64,
    cache_write_sum: u64,
    total_tokens: u64,
    turn_count: u64,
    late_night_tokens: u64,
    sessions: BTreeSet<(String, String)>,
    daily_totals: BTreeMap<Date, u64>,
    hourly_tokens: [u64; 24],
    late_hour_masks: BTreeMap<Date, u8>,
    vendor_map: BTreeMap<String, TokenTotals>,
    model_map: BTreeMap<(String, String), TokenTotals>,
    monthly_model_map: BTreeMap<(u8, String), u64>,
    focus: BTreeMap<i64, i64>,
}

impl AnnualStats {
    // 乱序补录可能把两个专注段连成一个。只检查时间点相邻的两个区间。
    fn add_focus(&mut self, at: i64) {
        let mut start = at;
        let mut end = at;
        if let Some((&lo, &hi)) = self.focus.range(..=at).next_back() {
            if hi >= at {
                return;
            }
            if at - hi <= FOCUS_GAP_MICROS {
                start = lo;
            }
        }
        if let Some((&lo, &hi)) = self.focus.range(at..).next()
            && lo - at <= FOCUS_GAP_MICROS
        {
            end = hi;
            self.focus.remove(&lo);
        }
        self.focus.insert(start, end);
    }

    fn extend(
        &mut self,
        year: i32,
        zone: &TimeZone,
        allowed_vendors: Option<&[String]>,
        events: &[SanitizedUsageEvent],
    ) {
        for event in events {
            if allowed_vendors
                .is_some_and(|filter| !filter.is_empty() && !filter.contains(&event.v))
            {
                continue;
            }
            let Ok(ts) = Timestamp::from_microsecond(event.t) else {
                continue;
            };
            let zoned = ts.to_zoned(zone.clone());
            if i32::from(zoned.year()) != year {
                continue;
            }

            let total = sanitized_total(event);
            self.input_sum = self.input_sum.saturating_add(event.i);
            self.output_sum = self.output_sum.saturating_add(event.o);
            self.cache_read_sum = self.cache_read_sum.saturating_add(event.r);
            self.cache_write_sum = self.cache_write_sum.saturating_add(event.w);
            self.total_tokens = self.total_tokens.saturating_add(total);
            self.turn_count = self.turn_count.saturating_add(1);

            let session_key = event
                .s
                .as_deref()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or(event.k.as_str());
            self.sessions
                .insert((event.v.clone(), session_key.to_owned()));

            let date = zoned.date();
            let month = date.month() as u8;
            let hour = usize::from(zoned.hour() as u8);
            if total > 0 {
                let entry = self.daily_totals.entry(date).or_insert(0);
                *entry = entry.saturating_add(total);
                let mm_entry = self
                    .monthly_model_map
                    .entry((month, event.m.clone()))
                    .or_insert(0);
                *mm_entry = mm_entry.saturating_add(total);
                if hour < 24 {
                    self.hourly_tokens[hour] = self.hourly_tokens[hour].saturating_add(total);
                }
                if hour < 6 {
                    self.late_night_tokens = self.late_night_tokens.saturating_add(total);
                    let mask = self.late_hour_masks.entry(date).or_insert(0);
                    *mask |= 1_u8 << hour;
                }
            }

            let v_entry = self.vendor_map.entry(event.v.clone()).or_default();
            v_entry.input = v_entry.input.saturating_add(event.i);
            v_entry.output = v_entry.output.saturating_add(event.o);
            v_entry.cache_read = v_entry.cache_read.saturating_add(event.r);
            v_entry.cache_write = v_entry.cache_write.saturating_add(event.w);
            v_entry.total = v_entry.total.saturating_add(total);

            let m_entry = self
                .model_map
                .entry((event.v.clone(), event.m.clone()))
                .or_default();
            m_entry.input = m_entry.input.saturating_add(event.i);
            m_entry.output = m_entry.output.saturating_add(event.o);
            m_entry.cache_read = m_entry.cache_read.saturating_add(event.r);
            m_entry.cache_write = m_entry.cache_write.saturating_add(event.w);
            m_entry.total = m_entry.total.saturating_add(total);

            self.add_focus(event.t);
        }
    }
    fn summary(
        &self,
        year: i32,
        time_zone_label: String,
        available_years: Vec<i32>,
        merged_device_count: u32,
        peer_statuses: Vec<AnnualPeerStatus>,
    ) -> AnnualUsageSummary {
        let input_sum = self.input_sum;
        let output_sum = self.output_sum;
        let cache_read_sum = self.cache_read_sum;
        let cache_write_sum = self.cache_write_sum;
        let total_tokens = self.total_tokens;
        let turn_count = self.turn_count;
        let late_night_tokens = self.late_night_tokens;
        let sessions = &self.sessions;
        let daily_totals = &self.daily_totals;
        let hourly_tokens = &self.hourly_tokens;
        let late_hour_masks = &self.late_hour_masks;
        let vendor_map = &self.vendor_map;
        let model_map = &self.model_map;
        let monthly_model_map = &self.monthly_model_map;
        let first_day = daily_totals.keys().next().map(format_date);
        let last_day = daily_totals.keys().next_back().map(format_date);
        let active_days = u32::try_from(daily_totals.len()).unwrap_or(u32::MAX);
        let longest_streak_days = longest_consecutive_days(daily_totals.keys().copied());

        let (peak_day, peak_day_tokens) = daily_totals
            .iter()
            .max_by(|(d1, t1), (d2, t2)| t1.cmp(t2).then_with(|| d2.cmp(d1)))
            .map(|(d, t)| (Some(format_date(d)), *t))
            .unwrap_or((None, 0));

        let peak_hour = hourly_tokens
            .iter()
            .enumerate()
            .filter(|(_, value)| **value > 0)
            .max_by(|(h1, v1), (h2, v2)| v1.cmp(v2).then_with(|| h2.cmp(h1)))
            .map(|(hour, _)| hour as u8);

        let late_night_share_pct = if total_tokens > 0 {
            (late_night_tokens as f64 / total_tokens as f64) * 100.0
        } else {
            0.0
        };

        let all_nighter_count = u32::try_from(
            late_hour_masks
                .values()
                .filter(|mask| mask.count_ones() >= ALL_NIGHTER_MIN_HOURS)
                .count(),
        )
        .unwrap_or(u32::MAX);
        let longest_late_night_streak = longest_consecutive_days(late_hour_masks.keys().copied());

        let (longest_focus_minutes, longest_focus_start, longest_focus_end) = focus_label(
            self.focus
                .iter()
                .map(|(&start, &end)| (start, end))
                .max_by_key(|(start, end)| (end - start, std::cmp::Reverse(*start))),
        );

        let mut vendors: Vec<AnnualVendorUsage> = vendor_map
            .iter()
            .filter(|(_, value)| value.total > 0)
            .map(|(vendor, value)| AnnualVendorUsage {
                vendor: vendor.to_string(),
                input: value.input,
                output: value.output,
                cache_read: value.cache_read,
                cache_write: value.cache_write,
                total_tokens: value.total,
            })
            .collect();
        vendors.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| a.vendor.cmp(&b.vendor))
        });

        let mut models: Vec<AnnualModelUsage> = model_map
            .iter()
            .filter(|(_, value)| value.total > 0)
            .map(|((vendor, model), value)| AnnualModelUsage {
                vendor: vendor.to_string(),
                model: model.to_string(),
                input: value.input,
                output: value.output,
                cache_read: value.cache_read,
                cache_write: value.cache_write,
                total_tokens: value.total,
            })
            .collect();
        models.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| a.model.cmp(&b.model))
                .then_with(|| a.vendor.cmp(&b.vendor))
        });

        let daily: Vec<AnnualDailyUsage> = daily_totals
            .iter()
            .map(|(date, total)| AnnualDailyUsage {
                day: format_date(date),
                total_tokens: *total,
            })
            .collect();

        let mut monthly_models: Vec<AnnualMonthlyModelUsage> = monthly_model_map
            .iter()
            .filter(|(_, total)| **total > 0)
            .map(|((month, model), total_tokens)| AnnualMonthlyModelUsage {
                month: *month,
                model: model.to_string(),
                total_tokens: *total_tokens,
            })
            .collect();
        monthly_models.sort_by(|a, b| {
            a.month
                .cmp(&b.month)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
                .then_with(|| a.model.cmp(&b.model))
        });

        AnnualUsageSummary {
            year,
            time_zone: time_zone_label,
            available_years,
            first_day,
            last_day,
            input: input_sum,
            output: output_sum,
            cache_read: cache_read_sum,
            cache_write: cache_write_sum,
            total_tokens,
            active_days,
            longest_streak_days,
            session_count: u64::try_from(sessions.len()).unwrap_or(u64::MAX),
            turn_count,
            late_night_share_pct,
            peak_hour,
            hourly_tokens: hourly_tokens.to_vec(),
            all_nighter_count,
            longest_late_night_streak,
            longest_focus_minutes,
            longest_focus_start,
            longest_focus_end,
            peak_day,
            peak_day_tokens,
            vendors,
            models,
            daily,
            monthly_models,
            merged_device_count,
            peer_statuses,
            default_handle: None,
        }
    }
}

fn format_date(date: &Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

fn longest_consecutive_days(dates: impl IntoIterator<Item = Date>) -> u32 {
    let mut best = 0_u32;
    let mut current = 0_u32;
    let mut previous: Option<Date> = None;
    for date in dates {
        if let Some(prev) = previous {
            if prev.tomorrow().ok() == Some(date) {
                current = current.saturating_add(1);
            } else if prev != date {
                current = 1;
            }
        } else {
            current = 1;
        }
        best = best.max(current);
        previous = Some(date);
    }
    best
}

fn focus_label(interval: Option<(i64, i64)>) -> (u32, Option<String>, Option<String>) {
    let Some((best_start, best_end)) = interval else {
        return (0, None, None);
    };
    let best_span = best_end - best_start;
    let minutes = if best_span <= 0 {
        1
    } else {
        u32::try_from((best_span + 30_000_000) / 60_000_000)
            .unwrap_or(u32::MAX)
            .max(1)
    };
    let start_iso = DateTime::from_timestamp_micros(best_start).map(|at| at.to_rfc3339());
    let end_iso = DateTime::from_timestamp_micros(best_end).map(|at| at.to_rfc3339());
    (minutes, start_iso, end_iso)
}

/// 仅保留最近一个查询，切换查询条件或账本代次时可随时丢弃。
#[derive(Default)]
pub struct AnnualCache {
    scope: String,
    cursor: i64,
    peers: Vec<PeerPages>,
    seen: std::collections::HashSet<(String, String)>,
    stats: AnnualStats,
}

pub struct AnnualQuery<'a> {
    pub year: i32,
    pub zone: &'a TimeZone,
    pub label: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub vendors: Option<&'a [String]>,
    pub available_years: Vec<i32>,
}

impl AnnualCache {
    /// 返回统计包及本轮参与合并的原始事件数，便于验证增量路径。
    pub fn update(
        &mut self,
        store: &SqliteStore,
        q: AnnualQuery<'_>,
        peers: &[PeerAnnualFetch],
    ) -> (AnnualUsageSummary, usize) {
        let generation = store.append_generation();
        let scope = format!(
            "{}:{}:{}:{}:{:?}",
            generation, q.start, q.end, q.label, q.vendors
        );
        let mut append = self.scope == scope
            && peers.len() == self.peers.len()
            && peers
                .iter()
                .zip(&self.peers)
                .all(|(new, old)| new.events.shares_prefix(old));
        let mut scanned = 0;
        let (merged, cursor) = loop {
            let after = if append { self.cursor } else { 0 };
            let rows = store.usage_page(q.start, q.end, after, u32::MAX);
            let cursor = rows.last().map_or(after, |(id, _)| *id);
            let local: Vec<_> = rows.into_iter().map(|(_, event)| event).collect();
            let remote: Vec<_> = peers
                .iter()
                .enumerate()
                .flat_map(|(idx, peer)| {
                    let first = if append {
                        self.peers[idx].pages.len()
                    } else {
                        0
                    };
                    peer.events.pages[first..].iter().map(|p| p.as_slice())
                })
                .collect();
            scanned += local.len() + remote.iter().map(|p| p.len()).sum::<usize>();
            let merged = merge_sanitized_events(&local, &remote);
            // 新增副本可能改变胜出记录或补齐会话。冲突时回到完整的跨机去重规则。
            if append
                && merged
                    .iter()
                    .any(|e| self.seen.contains(&(e.v.clone(), e.k.clone())))
            {
                append = false;
                continue;
            }
            if append && store.append_generation() != generation {
                append = false;
                continue;
            }
            break (merged, cursor);
        };
        if !append {
            *self = Self::default();
        }
        self.scope = scope;
        self.cursor = cursor;
        self.peers = peers.iter().map(|peer| peer.events.clone()).collect();
        self.stats.extend(q.year, q.zone, q.vendors, &merged);
        self.seen.extend(merged.into_iter().map(|e| (e.v, e.k)));
        let devices = 1 + peers
            .iter()
            .filter(|p| matches!(p.status.status.as_str(), "online" | "cached"))
            .count() as u32;
        let statuses = peers.iter().map(|p| p.status.clone()).collect();
        let result = self
            .stats
            .summary(q.year, q.label, q.available_years, devices, statuses);
        (result, scanned)
    }
}
