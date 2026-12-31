//! 本机系统摘要独立刷新；采样不持有桌面状态锁，也不发布到用量协议。
use quotanest_collector::platform::system_monitor::SystemSampler;
use quotanest_core::domain::system_monitor::{SystemSelection, SystemSnapshot};
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};

/// 两平台绘制共用文本与位约定；零指标只由宿主恢复图标。
#[derive(Clone, Debug, serde::Serialize)]
pub struct MenuContent {
    pub values: [String; 11],
    pub mask: u16,
    pub order: Vec<usize>,
    pub levels: u16,
    pub spacing: u8,
    #[serde(rename = "networkLengths")]
    pub network_lengths: [u8; 2],
    pub tooltip: String,
}

// 网速只占一列，编号 8 只决定下载行是否显示。
const DEFAULT_ORDER: [usize; 10] = [0, 1, 3, 9, 2, 4, 5, 6, 10, 7];

pub fn column_order(saved: &[usize]) -> Vec<usize> {
    let mut result = Vec::with_capacity(DEFAULT_ORDER.len());
    for &id in saved.iter().chain(&DEFAULT_ORDER) {
        if DEFAULT_ORDER.contains(&id) && !result.contains(&id) {
            result.push(id);
        }
    }
    result
}

#[tauri::command]
pub async fn menu_bar_preview(app: AppHandle) -> MenuContent {
    let prefs =
        crate::plugins::menu_preferences(&app, crate::preferences::snapshot(&app).preferences);
    menu_content(
        &crate::presentations::summary(&app),
        &prefs,
        &snapshot(&app),
    )
}

pub fn quota_text(
    window: Option<&quotanest_core::domain::compact_summary::CompactWindow>,
) -> String {
    window
        .map(|w| format!("{}%{}", w.remaining_pct_int, if w.stale { "*" } else { "" }))
        .unwrap_or_else(|| "—".into())
}

pub fn quota_level_bits(
    window: Option<&quotanest_core::domain::compact_summary::CompactWindow>,
) -> u8 {
    use quotanest_core::domain::compact_summary::QuotaLevel;
    match window.map(|w| w.level) {
        Some(QuotaLevel::Low) => 1,
        Some(QuotaLevel::Empty) => 2,
        _ => 0,
    }
}

/// 从真实控件边界寻找右侧优先的完整空白，忽略屏幕外矩形并合并重叠范围。
pub fn taskbar_gap(
    bounds: (i32, i32),
    occupied: &[(i32, i32)],
    width: i32,
    margin: i32,
) -> Option<i32> {
    if width <= 0 || margin < 0 || bounds.1 <= bounds.0 {
        return None;
    }
    let mut occupied: Vec<_> = occupied
        .iter()
        .map(|&(left, right)| (left.max(bounds.0), right.min(bounds.1)))
        .filter(|(left, right)| right > left)
        .collect();
    if occupied.is_empty() {
        return None;
    }
    occupied.sort_unstable();
    let mut cursor = bounds.0 + margin;
    let mut gap = None;
    for (left, right) in occupied {
        if left - cursor >= width + margin {
            gap = Some(left - width - margin);
        }
        cursor = cursor.max(right + margin);
    }
    if bounds.1 - margin - cursor >= width {
        gap = Some(bounds.1 - margin - width);
    }
    gap
}

pub fn menu_content(
    summary: &quotanest_core::domain::compact_summary::CompactSummary,
    prefs: &crate::types::DesktopPreferences,
    system: &SystemSnapshot,
) -> MenuContent {
    use quotanest_core::domain::{
        compact_summary::CompactAgent,
        system_monitor::{percent_text, speed_text_with_length},
    };
    let select = |agent: Option<&CompactAgent>, period: crate::types::MenuBarQuotaPeriod| {
        let weekly = period == crate::types::MenuBarQuotaPeriod::Weekly;
        let selected = agent
            .filter(|_| prefs.quota_fetch_enabled)
            .and_then(|agent| agent.menu_window(weekly));
        (
            quota_text(selected.map(|(w, _)| w)),
            quota_level_bits(selected.map(|(w, _)| w)),
            if selected.map_or(weekly, |(_, w)| w) {
                "整周"
            } else {
                "5 小时"
            },
        )
    };
    let periods = prefs.quota_periods();
    let (codex, codex_level, codex_period) = select(Some(&summary.codex), periods.codex);
    let (claude, claude_level, claude_period) = select(Some(&summary.claude), periods.claude);
    let (antigravity, antigravity_level, antigravity_period) =
        select(summary.antigravity.as_ref(), periods.antigravity);
    let tokens = crate::presentations::compact_tokens(crate::presentations::menu_today_tokens(
        summary,
        &prefs.menu_bar_items,
    ));
    let fable_window = summary
        .claude
        .fable_weekly
        .as_ref()
        .filter(|_| prefs.quota_fetch_enabled);
    let fable = quota_text(fable_window);
    let values = [
        codex,
        claude,
        tokens,
        fable,
        percent_text(system.cpu),
        percent_text(system.gpu),
        percent_text(system.ram),
        speed_text_with_length(system.upload, prefs.menu_bar_network_lengths.upload),
        speed_text_with_length(system.download, prefs.menu_bar_network_lengths.download),
        antigravity,
        percent_text(system.disk),
    ];
    let mask = if prefs.menu_bar_summary {
        let usage_mask = if prefs.quota_fetch_enabled {
            prefs.menu_bar_items.mask()
        } else {
            crate::types::MenuBarItems {
                codex: false,
                claude: false,
                claude_fable: false,
                antigravity: false,
                today_tokens: prefs.menu_bar_items.today_tokens,
            }
            .mask()
        };
        usage_mask | prefs.menu_bar_system_items.mask()
    } else {
        0
    };
    let labels = [
        format!("Codex {codex_period}剩余"),
        format!("Claude {claude_period}剩余"),
        "今日 Token".into(),
        "Fable 整周剩余".into(),
        "CPU".into(),
        "GPU".into(),
        "RAM".into(),
        "上传".into(),
        "下载".into(),
        format!("Antigravity {antigravity_period}剩余"),
        "硬盘".into(),
    ];
    let order = column_order(prefs.menu_bar_order.as_deref().unwrap_or_default());
    let tooltip = order
        .iter()
        .copied()
        .flat_map(|i| i..=if i == 7 { 8 } else { i })
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| format!("{} {}", labels[i], values[i]))
        .collect::<Vec<_>>()
        .join(" · ");
    MenuContent {
        values,
        order,
        mask,
        spacing: prefs.menu_bar_item_spacing,
        network_lengths: [
            prefs.menu_bar_network_lengths.upload,
            prefs.menu_bar_network_lengths.download,
        ],
        levels: u16::from(
            codex_level | (claude_level << 2) | (quota_level_bits(fable_window) << 6),
        ) | (u16::from(antigravity_level) << 8),
        tooltip: if prefs.quota_fetch_enabled {
            format!("{tooltip}\n* 表示额度读数待更新；系统指标每 2 秒更新；点击查看详情")
        } else if tooltip.is_empty() {
            "QuotaNest · 已关闭获取套餐余额".into()
        } else {
            format!("{tooltip}\n已关闭获取套餐余额；点击查看详情")
        },
    }
}

#[derive(Default)]
pub struct SystemMonitorState(pub Mutex<SystemSnapshot>);

pub fn snapshot(app: &AppHandle) -> SystemSnapshot {
    app.try_state::<SystemMonitorState>()
        .map(|s| s.0.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default()
}

pub fn start(app: AppHandle) {
    if !crate::platform::supports_summary() {
        return;
    }
    app.manage(SystemMonitorState::default());
    tauri::async_runtime::spawn(async move {
        let mut sampler = SystemSampler::default();
        let mut previous = SystemSelection::default();
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let prefs = crate::plugins::menu_preferences(
                &app,
                crate::preferences::snapshot(&app).preferences,
            );
            let selection = if prefs.menu_bar_summary {
                prefs.menu_bar_system_items.selection()
            } else {
                SystemSelection::default()
            };
            if !selection.any() && !previous.any() {
                continue;
            }
            // 原生 API 在阻塞线程运行，采样器连同基线在每次采样后返回。
            let Ok((next_sampler, value)) = tauri::async_runtime::spawn_blocking(move || {
                let value = sampler.sample(selection);
                (sampler, value)
            })
            .await
            else {
                return;
            };
            sampler = next_sampler;
            previous = selection;
            *app.state::<SystemMonitorState>()
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = value;
            crate::presentations::update_menu(&app);
        }
    });
}
