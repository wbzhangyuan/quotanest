//! 原生组件点击路由与设置；仅接受固定类型，拒绝任意 URL 参数。
use crate::{
    preferences,
    types::{DesktopSettings, WidgetPreferences},
};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

pub const KINDS: [&str; 4] = ["quota", "tokens", "overview", "details"];
#[derive(Default)]
pub struct PendingWidget(pub Mutex<Option<String>>);

pub fn parse_widget_url(value: &str) -> Option<&str> {
    value
        .strip_prefix("quotanest://widget/")
        .filter(|kind| KINDS.contains(kind))
}

pub fn open(app: &AppHandle, kind: &str) {
    if !KINDS.contains(&kind) {
        return;
    }
    *app.state::<PendingWidget>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(kind.into());
    // Ready 之前窗口尚未创建，只记下选择，待启动完成后再显示。
    if app.get_webview_window(crate::windows::MAIN).is_none() {
        return;
    }
    if let Err(error) = crate::commands::show(app, crate::windows::MAIN) {
        eprintln!("[widget] 打开设置失败：{error}");
    }
    let _ = app.emit_to(crate::windows::MAIN, "widget-configure", kind);
}

pub fn show_pending(app: &AppHandle) {
    let kind = app
        .state::<PendingWidget>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(kind) = kind {
        open(app, &kind);
    }
}

#[tauri::command]
pub async fn pending_widget(app: AppHandle) -> Option<String> {
    app.state::<PendingWidget>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

#[tauri::command]
pub async fn set_widget_preferences(
    app: AppHandle,
    kind: String,
    selection: WidgetPreferences,
) -> Result<DesktopSettings, String> {
    if !KINDS.contains(&kind.as_str()) || !["codex", "claude"].contains(&selection.vendor.as_str())
    {
        return Err("不支持的小组件或 Agent".into());
    }
    if [
        &selection.account_key,
        &selection.quota_model,
        &selection.token_model,
    ]
    .iter()
    .any(|s| s.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256))
    {
        return Err("小组件筛选值无效".into());
    }
    let result = preferences::save(&app, |next| {
        next.widgets.insert(kind, selection);
    })?;
    // 快照先更新，再请求重载，避免组件刚好取到保存前的数据。
    crate::presentations::refresh_widgets(&app);
    Ok(result)
}
