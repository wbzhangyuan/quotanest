//! 原生展示的后台刷新与最小回环快照。独立于采集 publish 锁。
//!
//! 摘要的判定全在 core 的 `compact_summary`；这里只负责把宿主才知道的东西
//! （现在几点、应用时区今天零点、阈值、adapter 的默认窗口 id）装进
//! [`SummaryContext`]，以及把算好的数字拼成菜单栏要的字符串。

use crate::{platform, preferences::PreferencesState, state::DesktopState, types::MenuBarItems};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::Utc;
use quotanest_core::domain::compact_summary::{
    CompactAgent, CompactSummary, SummaryContext, compact_summary, quota_level,
};
use quotanest_core::domain::quota_alerts::resolve_warning_thresholds;
use quotanest_core::domain::widget_content::{WidgetContent, widget_content};
use serde::Serialize;
use std::collections::BTreeMap;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};

pub const WIDGET_PORT: u16 = 47832;
/// 时区属于桌面展示偏好，不进入 core 的摘要模型。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetSummary {
    #[serde(flatten)]
    pub summary: CompactSummary,
    pub time_zone: Option<String>,
    pub quota_fetch_enabled: bool,
    pub widgets: BTreeMap<String, ConfiguredWidget>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfiguredWidget {
    pub vendor: String,
    pub account_label: String,
    pub quota_model: Option<String>,
    pub token_model: Option<String>,
    pub day_start: i64,
    #[serde(flatten)]
    pub content: WidgetContent,
}
type SharedSummary = Arc<Mutex<WidgetSummary>>;
struct WidgetBridge(SharedSummary);

fn selected_time_zone(app: &AppHandle) -> Option<String> {
    app.state::<PreferencesState>()
        .value
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .time_zone
        .clone()
}

fn widget_summary(app: &AppHandle) -> WidgetSummary {
    let time_zone = selected_time_zone(app);
    let preferences = crate::preferences::snapshot(app).preferences;
    let thresholds = [preferences.warning_quota_percent as f64, 0.0];
    let state = app.try_state::<DesktopState>();
    let report = state.as_ref().and_then(|s| s.outlet.latest_report());
    let now = Utc::now();
    let defaults = quotanest_collector::wiring::default_window_ids();
    let ctx = SummaryContext {
        now,
        today_start: crate::time_zone::day_start(now, time_zone.as_deref()),
        thresholds: &thresholds,
        default_window_ids: &defaults,
    };
    let widgets = crate::widget_settings::KINDS
        .into_iter()
        .map(|kind| {
            let selection = preferences.widgets.get(kind).cloned().unwrap_or_default();
            let mut content = widget_content(
                report.as_deref(),
                &ctx,
                &selection.vendor,
                selection.account_key.as_deref(),
                selection.quota_model.as_deref(),
                selection.token_model.as_deref(),
            );
            if !preferences.quota_fetch_enabled {
                content.short = None;
                content.weekly = None;
            }
            let account_key = selection.account_key.as_deref().or_else(|| {
                report.as_deref().and_then(|report| {
                    report
                        .accounts
                        .iter()
                        .find(|account| account.vendor == selection.vendor && account.is_current)
                        .map(|account| account.key.as_str())
                })
            });
            if let Some(rule) = preferences.display_rules.iter().find(|rule| {
                rule.vendor == selection.vendor && rule.account_key.as_deref() == account_key
            }) {
                let thresholds = resolve_warning_thresholds(
                    Some(rule.text_warning.then_some(rule.warning_percent)),
                    &[],
                );
                for window in [&mut content.short, &mut content.weekly]
                    .into_iter()
                    .flatten()
                {
                    window.level = quota_level(window.remaining_pct, &thresholds);
                }
            }
            (
                kind.into(),
                ConfiguredWidget {
                    vendor: selection.vendor,
                    account_label: if selection.account_key.is_some() {
                        "指定账号"
                    } else {
                        "当前账号"
                    }
                    .into(),
                    quota_model: selection.quota_model,
                    token_model: selection.token_model,
                    day_start: ctx.today_start.timestamp(),
                    content,
                },
            )
        })
        .collect();
    WidgetSummary {
        summary: summary_in_zone(app, time_zone.as_deref()),
        time_zone,
        quota_fetch_enabled: preferences.quota_fetch_enabled,
        widgets,
    }
}

pub fn refresh_widgets(app: &AppHandle) {
    if let Some(bridge) = app.try_state::<WidgetBridge>() {
        update_widget_summary(app, &bridge.0);
        platform::reload_widget();
    }
}

// 与显式刷新串行，定时任务不能用切换前计算的摘要覆盖刚保存的关闭态。
fn update_widget_summary(app: &AppHandle, shared: &SharedSummary) -> Option<CompactSummary> {
    let mut current = shared.lock().unwrap_or_else(|e| e.into_inner());
    let next = widget_summary(app);
    if *current == next {
        return None;
    }
    let summary = next.summary.clone();
    *current = next;
    Some(summary)
}

pub fn summary(app: &AppHandle) -> CompactSummary {
    summary_in_zone(app, selected_time_zone(app).as_deref())
}

fn summary_in_zone(app: &AppHandle, time_zone: Option<&str>) -> CompactSummary {
    let thresholds = warning_thresholds(app);
    let state = app.try_state::<DesktopState>();
    let report = state.as_ref().and_then(|s| s.outlet.latest_report());
    let now = Utc::now();
    let defaults = quotanest_collector::wiring::default_window_ids();
    let mut summary = compact_summary(
        report.as_deref(),
        &SummaryContext {
            now,
            today_start: crate::time_zone::day_start(now, time_zone),
            thresholds: &thresholds,
            default_window_ids: &defaults,
        },
    );
    let preferences = crate::preferences::snapshot(app).preferences;
    if !preferences.quota_fetch_enabled {
        for agent in [&mut summary.codex, &mut summary.claude]
            .into_iter()
            .chain(summary.antigravity.as_mut())
        {
            agent.short = None;
            agent.weekly = None;
            agent.fable_weekly = None;
        }
        return summary;
    }
    for (vendor, agent) in [
        ("codex", &mut summary.codex),
        ("claude", &mut summary.claude),
    ] {
        if let Some(rule) = crate::preferences::active_rule(&preferences, report.as_deref(), vendor)
        {
            apply_rule_level(agent, rule);
        }
    }
    if let (Some(agent), Some(rule)) = (
        summary.antigravity.as_mut(),
        crate::preferences::active_rule(&preferences, report.as_deref(), "antigravity"),
    ) {
        apply_rule_level(agent, rule);
    }
    summary
}

fn apply_rule_level(agent: &mut CompactAgent, rule: &crate::types::DisplayRule) {
    let thresholds =
        resolve_warning_thresholds(Some(rule.text_warning.then_some(rule.warning_percent)), &[]);
    for window in [&mut agent.short, &mut agent.weekly, &mut agent.fable_weekly]
        .into_iter()
        .flatten()
    {
        window.level = quota_level(window.remaining_pct, &thresholds);
    }
}

fn warning_thresholds(app: &AppHandle) -> [f64; 2] {
    let state = app.state::<PreferencesState>();
    let value = state.value.lock().unwrap_or_else(|e| e.into_inner());
    [value.warning_quota_percent as f64, 0.0]
}

/// 菜单栏那一格的今日 Token：按各来源开关汇总，未提供独立开关的来源仍随今日 Token 显示。
/// 勾选的厂商都还没有报告且无其它厂商用量时为 None，与 core「未拿到报告不是 0」的口径一致。
pub fn menu_today_tokens(summary: &CompactSummary, items: &MenuBarItems) -> Option<u64> {
    let picked = [
        (items.codex, summary.codex.today_tokens),
        (items.claude, summary.claude.today_tokens),
        (
            items.antigravity,
            summary
                .antigravity
                .as_ref()
                .and_then(|agent| agent.today_tokens),
        ),
        (items.today_tokens, summary.other_today_tokens),
    ];
    let mut total = None;
    for (visible, tokens) in picked {
        if let (true, Some(tokens)) = (visible, tokens) {
            total = Some(total.unwrap_or(0_u64).saturating_add(tokens));
        }
    }
    total
}

/// K / M / B 仅是展示缩写：一位小数、去掉尾零，源计数始终保持整数。
/// 与前端 `axisTokenLabel` 同一规则，`protocol/fixtures/compact-tokens.json` 两端同表断言。
pub fn compact_tokens(tokens: Option<u64>) -> String {
    let Some(tokens) = tokens else {
        return "—".into();
    };
    for (divisor, suffix) in [(1_000_000_000_u64, "B"), (1_000_000, "M"), (1_000, "K")] {
        if tokens >= divisor {
            let scaled = (tokens as f64 / divisor as f64 * 10.0).round() / 10.0;
            let text = format!("{scaled:.1}");
            let text = text.strip_suffix(".0").unwrap_or(&text);
            return format!("{text}{suffix}");
        }
    }
    tokens.to_string()
}

pub fn update_menu(app: &AppHandle) {
    let current = summary(app);
    platform::update_menu(app, &current);
}

/// 同机应用可读取聚合值。拒绝浏览器 Origin 与非固定 Host，不提供 CORS。
pub async fn widget_response(State(state): State<SharedSummary>, headers: HeaderMap) -> Response {
    if headers.contains_key("origin")
        || headers.get("host").and_then(|h| h.to_str().ok())
            != Some(format!("127.0.0.1:{WIDGET_PORT}").as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let summary = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
    ([("cache-control", "no-store")], Json(summary)).into_response()
}

pub fn start(app: AppHandle) {
    crate::system_monitor::start(app.clone());
    if !platform::supports_summary() {
        return;
    }
    let shared = Arc::new(Mutex::new(widget_summary(&app)));
    app.manage(WidgetBridge(Arc::clone(&shared)));
    tauri::async_runtime::spawn(async move {
        let listener = if platform::supports_widgets() {
            match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, WIDGET_PORT)).await
            {
                Ok(listener) => Some(listener),
                Err(error) => {
                    let message = format!("桌面组件接口启动失败（{WIDGET_PORT}）：{error}");
                    eprintln!("[widget] {message}");
                    *app.state::<PreferencesState>()
                        .bridge_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(message);
                    None
                }
            }
        } else {
            None
        };
        if let Some(listener) = listener {
            let router = Router::new()
                .route("/widget", get(widget_response))
                .with_state(Arc::clone(&shared));
            tauri::async_runtime::spawn(async move {
                if let Err(error) = axum::serve(listener, router).await {
                    eprintln!("[widget] 接口停止：{error}");
                }
            });
        }
        let mut last_reload = Instant::now()
            .checked_sub(Duration::from_secs(60))
            .unwrap_or_else(Instant::now);
        let mut dirty = false;
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            platform::refresh_taskbar(&app);
            if let Some(summary) = update_widget_summary(&app, &shared) {
                platform::update_menu(&app, &summary);
                dirty = true;
            }
            if dirty && last_reload.elapsed() >= Duration::from_secs(60) {
                platform::reload_widget();
                last_reload = Instant::now();
                dirty = false;
            }
        }
    });
}
