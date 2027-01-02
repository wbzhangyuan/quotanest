//! 桌面偏好单独原子落盘；不触及采集配置、认证或数据库。

use crate::types::{
    CalendarPreferences, CalendarWorkSchedule, DashboardItems, DesktopPreferences, DesktopSettings,
    DisplayRule, MenuBarItems, MenuBarQuotaPeriod, PopoverItems, SystemMonitorItems,
};
use quotanest_protocol::models::UsageReport;
use std::collections::BTreeSet;
use std::{path::PathBuf, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager};

pub struct PreferencesState {
    pub value: Mutex<DesktopPreferences>,
    pub bridge_error: Mutex<Option<String>>,
    /// 启动时偏好文件读不到或解析不了的原因；壳照常起来，设置页把它显示出来。
    pub preferences_error: Mutex<Option<String>>,
    /// 发生容错恢复时保留原始内容，首次保存前另存备份。
    original_invalid: Mutex<Option<Vec<u8>>>,
    path: PathBuf,
}

/// 把磁盘上的偏好文件变成偏好值：缺文件是正常的首次启动；坏文件或读不到**不阻止启动**，
/// 退回默认值并把原因带出来。这是桌面壳「非致命错误只报告、不退出」的规矩。
pub fn load_preferences(
    bytes: Result<Vec<u8>, std::io::Error>,
) -> (DesktopPreferences, Option<String>) {
    match bytes {
        Ok(bytes) => match parse_preferences(&bytes) {
            Ok((mut preferences, mut errors)) => {
                if let Err(error) =
                    validate_menu_bar_item_spacing(preferences.menu_bar_item_spacing)
                {
                    preferences.menu_bar_item_spacing = crate::types::DEFAULT_MENU_BAR_ITEM_SPACING;
                    errors.push(format!("{error}，已恢复默认项目间距"));
                }
                if let Err(error) =
                    validate_message_push_interval(preferences.message_push_interval_minutes)
                {
                    preferences.message_push_interval_minutes =
                        DesktopPreferences::default().message_push_interval_minutes;
                    errors.push(format!("{error}，已恢复默认推送频率"));
                }
                if let Err(error) =
                    validate_warning_quota_percent(preferences.warning_quota_percent)
                {
                    preferences.warning_quota_percent =
                        DesktopPreferences::default().warning_quota_percent;
                    errors.push(format!("{error}，已恢复默认预警额度"));
                }
                if let Err(error) = crate::time_zone::validate(preferences.time_zone.as_deref()) {
                    preferences.time_zone = None;
                    errors.push(format!("{error}，已恢复跟随系统时区"));
                }
                if preferences.popover_items.is_none() {
                    let enabled = |vendor: &str, legacy: bool| {
                        legacy
                            || preferences
                                .display_rules
                                .iter()
                                .any(|rule| rule.vendor == vendor && rule.popover)
                    };
                    let claude = enabled("claude", preferences.menu_bar_items.claude);
                    preferences.popover_items = Some(PopoverItems {
                        codex: enabled("codex", preferences.menu_bar_items.codex),
                        claude,
                        claude_fable: claude,
                        today_tokens: true,
                        ..PopoverItems::default()
                    });
                }
                let error = (!errors.is_empty()).then(|| errors.join("；"));
                (preferences, error)
            }
            Err(e) => (
                DesktopPreferences::default(),
                Some(format!("桌面设置格式错误，已按默认值启动：{e}")),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (DesktopPreferences::default(), None),
        Err(e) => (
            DesktopPreferences::default(),
            Some(format!("读取桌面设置失败，已按默认值启动：{e}")),
        ),
    }
}

/// 单条坏规则不能使其他账号规则或全局设置丢失；重复项保留首条有效规则。
fn parse_preferences(bytes: &[u8]) -> Result<(DesktopPreferences, Vec<String>), serde_json::Error> {
    let mut json: serde_json::Value = serde_json::from_slice(bytes)?;
    let mut errors = Vec::new();
    if let Some(raw) = json.get_mut("menuBarOrder") {
        let saved = serde_json::from_value::<Vec<usize>>(raw.clone()).unwrap_or_default();
        let order = crate::system_monitor::column_order(&saved);
        if order != saved {
            *raw = serde_json::to_value(order)?;
            errors.push("菜单栏顺序无效，已补齐可用项目".into());
        }
    }
    if let Some(raw) = json.get_mut("menuBarNetworkLengths") {
        if !raw.is_object() {
            *raw = serde_json::json!({});
            errors.push("网速数据长度无效，已恢复默认长度".into());
        }
        for direction in ["upload", "download"] {
            if let Some(value) = raw.get_mut(direction)
                && !value.as_u64().is_some_and(|n| (3..=8).contains(&n))
            {
                *value = serde_json::json!(3);
                errors.push(format!("{direction} 网速数据长度无效，已恢复为 3 个字符"));
            }
        }
    }
    if let Some(raw) = json.get_mut("calendar") {
        let valid = serde_json::from_value::<CalendarPreferences>(raw.clone())
            .is_ok_and(|value| validate_calendar_preferences(&value).is_ok());
        if !valid {
            *raw = serde_json::to_value(CalendarPreferences::default())?;
            errors.push("日历设置无效，已恢复默认日历设置".into());
        }
    }
    if let Some(raw) = json.get_mut("displayRules") {
        let mut valid = Vec::<DisplayRule>::new();
        if let Some(rows) = raw.as_array() {
            for (index, row) in rows.iter().enumerate() {
                if let Ok(rule) = serde_json::from_value::<DisplayRule>(row.clone()) {
                    valid.push(rule);
                    if validate_display_rules(&valid).is_ok() {
                        continue;
                    }
                    valid.pop();
                }
                errors.push(format!("第 {} 条显示规则无效，已跳过", index + 1));
            }
        } else {
            errors.push("显示规则格式错误，已跳过无效显示规则".into());
        }
        *raw = serde_json::to_value(valid)?;
    }
    Ok((serde_json::from_value(json)?, errors))
}

/// 备份使用独占创建，既不覆盖旧备份，也不在备份失败时覆盖原文件。
pub fn backup_invalid_preferences(path: &std::path::Path, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    for index in 0..10_000 {
        let backup = path.with_extension(format!("recovery-{index}.json"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(mut file) => {
                file.write_all(bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(|e| format!("备份原设置失败，尚未覆盖原文件：{e}"))?;
                return Ok(backup);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("备份原设置失败，尚未覆盖原文件：{e}")),
        }
    }
    Err("原设置备份数量过多，尚未覆盖原文件".into())
}

pub fn initialize(app: &AppHandle) -> Result<(), String> {
    let path = app
        .path()
        .app_config_dir()
        .map_err(|e| e.to_string())?
        .join("desktop-settings.json");
    let bytes = std::fs::read(&path);
    let original = bytes.as_ref().ok().cloned();
    let (preferences, preferences_error) = load_preferences(bytes);
    let original_invalid = preferences_error.as_ref().and(original);
    if let Some(error) = &preferences_error {
        eprintln!("[settings] {error}");
    }
    app.manage(PreferencesState {
        value: Mutex::new(preferences),
        bridge_error: Mutex::new(None),
        preferences_error: Mutex::new(preferences_error),
        original_invalid: Mutex::new(original_invalid),
        path,
    });
    Ok(())
}

pub fn snapshot(app: &AppHandle) -> DesktopSettings {
    let state = app.state::<PreferencesState>();
    DesktopSettings {
        preferences: state
            .value
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        menu_bar_supported: crate::platform::supports_summary(),
        widget_bridge_error: state
            .bridge_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
        preferences_error: state
            .preferences_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone(),
    }
}

#[tauri::command]
pub async fn desktop_settings(app: AppHandle) -> Result<DesktopSettings, String> {
    Ok(snapshot(&app))
}

#[tauri::command]
pub async fn set_message_push(app: AppHandle, enabled: bool) -> Result<DesktopSettings, String> {
    save(&app, |next| next.message_push_enabled = enabled)
}

#[tauri::command]
pub async fn set_message_push_interval(
    app: AppHandle,
    minutes: u32,
) -> Result<DesktopSettings, String> {
    validate_message_push_interval(minutes)?;
    save(&app, |next| next.message_push_interval_minutes = minutes)
}

#[tauri::command]
pub async fn set_warning_quota_percent(
    app: AppHandle,
    percent: u8,
) -> Result<DesktopSettings, String> {
    validate_warning_quota_percent(percent)?;
    save(&app, |next| next.warning_quota_percent = percent)
}

#[tauri::command]
pub async fn set_display_rules(
    app: AppHandle,
    rules: Vec<DisplayRule>,
) -> Result<DesktopSettings, String> {
    validate_display_rules(&rules)?;
    save(&app, |next| next.display_rules = rules)
}

pub fn validate_display_rules(rules: &[DisplayRule]) -> Result<(), String> {
    if rules.len() > 128 {
        return Err("显示规则最多 128 条".into());
    }
    let mut keys = BTreeSet::new();
    for rule in rules {
        if rule.vendor.is_empty()
            || rule.vendor.len() > 64
            || !rule
                .vendor
                .bytes()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
        {
            return Err("显示规则包含无效模型标识".into());
        }
        if rule
            .account_key
            .as_ref()
            .is_some_and(|key| key.is_empty() || key.len() > 256)
        {
            return Err("显示规则包含无效账号标识".into());
        }
        if rule.email.as_ref().is_some_and(|email| email.len() > 320) {
            return Err("显示规则包含无效账号邮箱".into());
        }
        if !keys.insert((rule.vendor.as_str(), rule.account_key.as_deref())) {
            return Err("同一模型和账号只能有一条显示规则".into());
        }
        validate_warning_quota_percent(rule.warning_percent)?;
        if let Some(minutes) = rule.message_push_interval_minutes {
            validate_message_push_interval(minutes)?;
        }
        if rule
            .quota_fetch_interval_seconds
            .is_some_and(|seconds| seconds < 60)
        {
            return Err("获取频率必须为至少 60 秒的整数".into());
        }
    }
    Ok(())
}

/// 当前账号匹配的规则；找不到时沿用旧设置。
pub fn active_rule<'a>(
    preferences: &'a DesktopPreferences,
    report: Option<&UsageReport>,
    vendor: &str,
) -> Option<&'a DisplayRule> {
    let account_key = report
        .and_then(|report| {
            report
                .accounts
                .iter()
                .find(|account| account.vendor == vendor && account.is_current)
        })
        .map(|account| account.key.as_str());
    preferences
        .display_rules
        .iter()
        .find(|rule| rule.vendor == vendor && rule.account_key.as_deref() == account_key)
}

pub fn warning_rules(
    preferences: &DesktopPreferences,
) -> quotanest_core::application::QuotaWarningRules {
    preferences
        .display_rules
        .iter()
        .map(|rule| {
            (
                (rule.vendor.clone(), rule.account_key.clone()),
                (rule.text_warning || rule.message_push).then_some(rule.warning_percent),
            )
        })
        .collect()
}

/// Antigravity 默认额度读取周期（5 分钟），避免后台高频轮询消费级账号额度；
/// 用户可在预警推送设置中单独覆写。
pub const DEFAULT_ANTIGRAVITY_FETCH_INTERVAL_SECONDS: u32 = 300;

/// 只传递显式获取频率；未显式配置时，Antigravity 默认 300 秒，其余采用桌面宿主默认 60 秒。
pub fn quota_fetch_rules(
    preferences: &DesktopPreferences,
) -> quotanest_core::application::QuotaFetchRules {
    let mut rules: quotanest_core::application::QuotaFetchRules = preferences
        .display_rules
        .iter()
        .filter_map(|rule| {
            rule.quota_fetch_interval_seconds
                .map(|seconds| ((rule.vendor.clone(), rule.account_key.clone()), seconds))
        })
        .collect();
    rules
        .entry(("antigravity".to_string(), None))
        .or_insert(DEFAULT_ANTIGRAVITY_FETCH_INTERVAL_SECONDS);
    rules
}

pub fn validate_warning_quota_percent(percent: u8) -> Result<(), String> {
    if !(1..=99).contains(&percent) {
        return Err("预警额度必须为 1 至 99 之间的整数百分比".into());
    }
    Ok(())
}

/// 分钟数必须为正整数；整数类型在 IPC 反序列化时同时约束小数、负数与溢出。
pub fn validate_message_push_interval(minutes: u32) -> Result<(), String> {
    if minutes == 0 {
        return Err("推送频率必须为至少 1 分钟的整数".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn set_menu_bar_summary(
    app: AppHandle,
    enabled: bool,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    save(&app, |next| next.menu_bar_summary = enabled)
}

#[tauri::command]
pub async fn set_menu_bar_items(
    app: AppHandle,
    items: MenuBarItems,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    save(&app, |next| next.menu_bar_items = items)
}

#[derive(serde::Deserialize)]
pub struct SystemMonitorItemsUpdate {
    #[serde(flatten)]
    items: SystemMonitorItems,
    disk: Option<bool>,
}

impl SystemMonitorItemsUpdate {
    pub fn apply(self, previous: SystemMonitorItems) -> SystemMonitorItems {
        SystemMonitorItems {
            // 旧插件没有提交 DISK 开关时，沿用当前设置。
            disk: self.disk.unwrap_or(previous.disk),
            ..self.items
        }
    }
}

#[tauri::command]
pub async fn set_menu_bar_system_items(
    app: AppHandle,
    items: SystemMonitorItemsUpdate,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    save(&app, |next| {
        next.menu_bar_system_items = items.apply(next.menu_bar_system_items);
    })
}

pub fn validate_menu_bar_network_length(length: u8) -> Result<(), String> {
    if !(3..=8).contains(&length) {
        return Err("网速数据长度须为 3–8 个字符".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn set_menu_bar_network_length(
    app: AppHandle,
    direction: String,
    length: u8,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    validate_menu_bar_network_length(length)?;
    if direction != "upload" && direction != "download" {
        return Err("网速方向无效".into());
    }
    save(&app, |preferences| {
        if direction == "upload" {
            preferences.menu_bar_network_lengths.upload = length;
        } else {
            preferences.menu_bar_network_lengths.download = length;
        }
    })
}

pub fn validate_menu_bar_item_spacing(spacing: u8) -> Result<(), String> {
    if spacing > 24 {
        return Err("项目间距必须为 0 至 24 之间的整数".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn set_menu_bar_order(
    app: AppHandle,
    order: Vec<usize>,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    if crate::system_monitor::column_order(&order) != order {
        return Err("菜单栏项目顺序无效，请重新读取设置".into());
    }
    save(&app, |next| next.menu_bar_order = Some(order))
}

#[tauri::command]
pub async fn set_menu_bar_item_spacing(
    app: AppHandle,
    spacing: u8,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    validate_menu_bar_item_spacing(spacing)?;
    save(&app, |next| next.menu_bar_item_spacing = spacing)
}

#[tauri::command]
pub async fn set_popover_items(
    app: AppHandle,
    items: PopoverItems,
) -> Result<DesktopSettings, String> {
    // 弹窗显示只控制卡片；后台启停由插件管理页单独控制。
    save(&app, |next| next.popover_items = Some(items))
}

#[tauri::command]
pub async fn set_dashboard_items(
    app: AppHandle,
    items: DashboardItems,
) -> Result<DesktopSettings, String> {
    // 主界面显示仅控制前端展示，不停止后台采集或清理历史。
    save(&app, |next| next.dashboard_items = items)
}

#[tauri::command]
pub async fn set_menu_bar_quota_period(
    app: AppHandle,
    vendor: String,
    period: MenuBarQuotaPeriod,
) -> Result<DesktopSettings, String> {
    require_menu_support()?;
    let selection: fn(&mut crate::types::MenuBarQuotaPeriods) -> &mut MenuBarQuotaPeriod =
        match vendor.as_str() {
            "codex" => |periods| &mut periods.codex,
            "claude" => |periods| &mut periods.claude,
            "antigravity" => |periods| &mut periods.antigravity,
            _ => return Err("不支持的任务栏厂商".into()),
        };
    let report = app
        .try_state::<crate::state::DesktopState>()
        .and_then(|state| state.outlet.latest_report());
    validate_menu_bar_quota_period(report.as_deref(), &vendor, period)?;
    save(&app, |next| {
        let mut periods = next.quota_periods();
        *selection(&mut periods) = period;
        next.menu_bar_quota_periods = Some(periods);
    })
}

/// 使用最新报告校验，防止界面加载后账号变化仍保存已不可用的周期。
pub fn validate_menu_bar_quota_period(
    report: Option<&UsageReport>,
    vendor: &str,
    period: MenuBarQuotaPeriod,
) -> Result<(), String> {
    let options = crate::types::menu_bar_quota_options(report, vendor);
    if options.is_empty() {
        return Err("额度信息待获取，请稍后重试。".into());
    }
    if !options.contains(&period) {
        return Err("当前账号未提供所选额度周期，请选择可用周期。".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn set_time_zone(
    app: AppHandle,
    time_zone: Option<String>,
) -> Result<DesktopSettings, String> {
    crate::time_zone::validate(time_zone.as_deref())?;
    save(&app, |next| next.time_zone = time_zone)
}

pub fn validate_calendar_preferences(options: &CalendarPreferences) -> Result<(), String> {
    let valid_weekdays = |days: &[u8]| {
        days.iter().all(|day| *day <= 6) && days.iter().collect::<BTreeSet<_>>().len() == days.len()
    };
    if options.week_start > 6
        || !valid_weekdays(&options.highlighted_weekdays)
        || !valid_weekdays(&options.custom_rest_weekdays)
    {
        return Err("星期必须为周一至周日，高亮星期和自定义休息日各自不能重复".into());
    }
    if let Some(day) = options.big_week_start.as_deref() {
        let date = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
            .map_err(|_| "大周参考日期无效".to_string())?;
        if date.format("%Y-%m-%d").to_string() != day
            || !("1900-02-01"..="2100-10-31").contains(&day)
        {
            return Err("大周参考日期超出可选范围".into());
        }
    } else if options.work_schedule == CalendarWorkSchedule::Alternating {
        return Err("大小周需要指定大周参考日期".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn set_calendar_preferences(
    app: AppHandle,
    options: CalendarPreferences,
) -> Result<DesktopSettings, String> {
    validate_calendar_preferences(&options)?;
    save(&app, |next| next.calendar = options)
}

fn require_menu_support() -> Result<(), String> {
    if !crate::platform::supports_summary() {
        return Err("当前平台不支持任务栏摘要".into());
    }
    Ok(())
}

pub(crate) fn set_quota_fetch_enabled(
    app: &AppHandle,
    enabled: bool,
) -> Result<DesktopSettings, String> {
    save(app, |next| next.quota_fetch_enabled = enabled)
}

/// 保存用户手动停用的 AI 来源并热更新采集运行时。
#[tauri::command]
pub async fn set_disabled_agents(
    app: AppHandle,
    disabled_agents: Vec<String>,
) -> Result<DesktopSettings, String> {
    let normalized: BTreeSet<String> = disabled_agents
        .into_iter()
        .map(|vendor| vendor.trim().to_ascii_lowercase())
        .filter(|vendor| !vendor.is_empty() && vendor.len() <= 64)
        .collect();
    let stored: Vec<String> = normalized.iter().cloned().collect();
    let settings = save(&app, |next| next.disabled_agents = stored)?;
    if let Some(desktop) = app.try_state::<crate::state::DesktopState>() {
        desktop
            .assembly
            .runtime()
            .set_disabled_agents(normalized)
            .await;
        crate::commands::push_status(&app);
        crate::presentations::refresh_widgets(&app);
    }
    Ok(settings)
}

pub fn write_preferences(path: &std::path::Path, value: &DesktopPreferences) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let parent = path.parent().ok_or("设置目录无效")?;
    std::fs::create_dir_all(parent).map_err(|e| format!("创建设置目录失败：{e}"))?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|e| format!("保存设置失败：{e}"))?;
    std::fs::rename(temporary, path).map_err(|e| format!("保存设置失败：{e}"))
}

pub(crate) fn save(
    app: &AppHandle,
    update: impl FnOnce(&mut DesktopPreferences),
) -> Result<DesktopSettings, String> {
    let state = app.state::<PreferencesState>();
    let mut value = state.value.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = value.clone();
    update(&mut next);
    let warning_changed = next.warning_quota_percent != value.warning_quota_percent;
    let rules_changed = next.display_rules != value.display_rules;
    let quota_changed = next.quota_fetch_enabled != value.quota_fetch_enabled;
    let notifications_changed = next.message_push_enabled != value.message_push_enabled
        || next.message_push_interval_minutes != value.message_push_interval_minutes
        || next.notifications != value.notifications;
    let mut original = state
        .original_invalid
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(bytes) = original.as_ref() {
        backup_invalid_preferences(&state.path, bytes)?;
        *original = None;
    }
    drop(original);
    write_preferences(&state.path, &next)?;
    *value = next;
    if (warning_changed || rules_changed)
        && let Some(desktop) = app.try_state::<crate::state::DesktopState>()
    {
        desktop
            .assembly
            .runtime()
            .set_warning_quota_percent(value.warning_quota_percent);
        desktop
            .assembly
            .runtime()
            .set_warning_rules(warning_rules(&value));
        desktop
            .assembly
            .runtime()
            .set_quota_fetch_rules(quota_fetch_rules(&value), Some(60));
    }
    if quota_changed && let Some(desktop) = app.try_state::<crate::state::DesktopState>() {
        desktop
            .assembly
            .runtime()
            .set_quota_fetch_enabled(value.quota_fetch_enabled);
    }
    drop(value);
    *state
        .preferences_error
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    crate::presentations::update_menu(app);
    if warning_changed || rules_changed || quota_changed {
        crate::presentations::refresh_widgets(app);
        crate::commands::push_status(app);
    }
    let settings = snapshot(app);
    let _ = app.emit("desktop-settings", &settings);
    if notifications_changed {
        crate::notifications::broadcast_status(app);
    }
    Ok(settings)
}
