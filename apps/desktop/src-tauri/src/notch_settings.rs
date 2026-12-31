//! 刘海设置复用偏好保存及原生平台入口，不进入采集或数据库。
use crate::types::{DesktopSettings, NotchPreferences, NotchSnapshot};
use tauri::{AppHandle, Manager};

#[derive(Default)]
pub struct NotchActions(pub tokio::sync::Mutex<()>);

/// 普通窗口存在时始终显示 Dock；常驻偏好只补充无窗口时的显示。
pub fn dock_icon_visible(has_window: bool, always_show: Option<bool>) -> bool {
    has_window || always_show == Some(true)
}

/// 应用行为逐字段更新，保留刘海选项及其他并发保存的偏好。
pub fn application_options(
    mut current: NotchPreferences,
    key: &str,
    enabled: bool,
) -> Result<NotchPreferences, String> {
    match key {
        "windowAlwaysOnTop" => current.window_always_on_top = enabled,
        "showMenuBarIcon" => current.show_menu_bar_icon = enabled,
        "showDockIcon" => current.show_dock_icon = Some(enabled),
        "launchAtLogin" => current.launch_at_login = enabled,
        "showWindowOnLaunch" => current.show_window_on_launch = enabled,
        _ => return Err("不支持的应用行为设置".into()),
    }
    Ok(current)
}

/// 旧插件传入的整份设置只能更新刘海字段，不覆盖宿主应用行为。
pub fn plugin_notch_options(
    mut current: NotchPreferences,
    requested: NotchPreferences,
    login_change: Option<bool>,
) -> Result<NotchPreferences, String> {
    if login_change.is_some() {
        return Err("登录时启动请在通用设置中修改".into());
    }
    current.always_hide = requested.always_hide;
    current.double_click_hide = requested.double_click_hide;
    Ok(current)
}

#[tauri::command]
pub async fn set_application_behavior(
    app: AppHandle,
    key: String,
    enabled: bool,
) -> Result<DesktopSettings, String> {
    let actions = app.state::<NotchActions>();
    let _guard = actions.0.lock().await;
    let current = crate::preferences::snapshot(&app).preferences.notch;
    let options = application_options(current, &key, enabled)?;
    if key == "launchAtLogin" {
        crate::platform::notch_command(serde_json::json!({
            "operation": "application", "loginChange": enabled
        }))
        .await?;
    }
    let settings = crate::preferences::save(&app, |next| next.notch = options)
        .map_err(|error| format!("保存应用行为失败：{error}。请重新检查当前状态"))?;
    crate::platform::apply_notch_window_options(&app, &settings.preferences.notch)?;
    Ok(settings)
}

#[tauri::command]
pub async fn notch_status() -> Result<NotchSnapshot, String> {
    crate::platform::notch_command(serde_json::json!({ "operation": "status" })).await
}

#[tauri::command]
pub async fn set_notch_settings(
    app: AppHandle,
    options: NotchPreferences,
    hidden: Option<bool>,
    login_change: Option<bool>,
) -> Result<DesktopSettings, String> {
    let actions = app.state::<NotchActions>();
    let _guard = actions.0.lock().await;
    let current = crate::preferences::snapshot(&app).preferences.notch;
    let options = normalize_options(
        plugin_notch_options(current, options, login_change)?,
        hidden,
        None,
    );
    crate::platform::notch_command(serde_json::json!({
        "operation": "apply", "options": options, "hidden": hidden, "loginChange": login_change
    }))
    .await?;
    let settings = crate::preferences::save(&app, |next| next.notch = options)
        .map_err(|error| format!("系统操作已完成，但保存偏好失败：{error}。请重新检查当前状态"))?;
    crate::platform::apply_notch_window_options(&app, &settings.preferences.notch)?;
    Ok(settings)
}

/// 手动恢复必须关闭自动隐藏；登录操作只接受当前显式点击的值。
pub fn normalize_options(
    mut options: NotchPreferences,
    hidden: Option<bool>,
    login_change: Option<bool>,
) -> NotchPreferences {
    if hidden == Some(false) {
        options.always_hide = false;
    }
    if let Some(login) = login_change {
        options.launch_at_login = login;
    }
    options
}

pub fn initialize(app: &AppHandle) {
    app.manage(NotchActions::default());
    let options = crate::preferences::snapshot(app).preferences.notch;
    if let Err(error) = crate::platform::apply_notch_window_options(app, &options) {
        eprintln!("[notch] 窗口偏好无法应用：{error}");
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        apply_plugin_policy(&app).await;
    });
}

/// 停用插件停止自动隐藏及双击响应；屏幕当前模式、登录项和保存偏好保持。
pub async fn apply_plugin_policy(app: &AppHandle) {
    let Some(actions) = app.try_state::<NotchActions>() else {
        return;
    };
    let _guard = actions.0.lock().await;
    let granted = app
        .try_state::<crate::plugins::PluginState>()
        .is_some_and(|state| {
            state
                .grants
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .contains("notch.control")
        });
    let mut options = crate::preferences::snapshot(app).preferences.notch;
    if !granted {
        options.always_hide = false;
        options.double_click_hide = false;
    }
    if let Err(error) =
        crate::platform::notch_command(serde_json::json!({"operation":"start","options":options}))
            .await
    {
        eprintln!("[notch] 插件原生策略无法应用：{error}");
    }
}
