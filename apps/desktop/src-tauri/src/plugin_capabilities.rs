//! 具名平台能力：复用已有调用链，拒绝任意 IPC 转发、密钥及会话正文读取。
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

pub fn permission(method: &str) -> Option<&'static str> {
    match method {
        "preferences.read" => Some("preferences.read"),
        "usage.status"
        | "usage.report"
        | "usage.history"
        | "usage.histogram"
        | "usage.speeds"
        | "usage.annual"
        | "usage.lan-peers"
        | "usage.lan-peer-test" => Some("usage.read"),
        "usage.quota-fetch"
        | "usage.refresh"
        | "usage.rules"
        | "usage.menu"
        | "usage.period"
        | "usage.dashboard"
        | "usage.sources"
        | "usage.lan-peer-save"
        | "usage.lan-peer-remove" => Some("usage.settings"),
        "usage.export" | "usage.export-image" => Some("usage.export"),
        "calendar.events" => Some("calendar.read"),
        "calendar.settings" => Some("calendar.settings"),
        "system.snapshot" | "system.memory" => Some("system.read"),
        "system.menu" | "system.network-length" => Some("system.settings"),
        "notch.status" => Some("notch.read"),
        "notch.settings" => Some("notch.control"),
        "notifications.status" => Some("notifications.read"),
        "notifications.send" => Some("notifications.send"),
        "window.settings" => Some("preferences.read"),
        _ => None,
    }
}

pub fn event_permission(event: &str) -> Option<&'static str> {
    match event {
        "report" | "status" => Some("usage.read"),
        "desktop-settings" | "focus" | "refresh" | "plugins-changed" => Some("preferences.read"),
        "notifications-status" => Some("notifications.read"),
        _ => None,
    }
}

pub fn display_report(mut report: Value) -> Value {
    // 只保留现有展示合同；不把会话消息、标题、工作区路径交给插件。
    if let Some(body) = report.get_mut("report").and_then(Value::as_object_mut) {
        body.retain(|key, _| {
            matches!(
                key.as_str(),
                "schemaVersion" | "generatedAt" | "accounts" | "quotas" | "usage" | "notices"
            )
        });
        body.insert("sessions".into(), json!([]));
        body.insert("turns".into(), json!([]));
    }
    if let Some(root) = report.as_object_mut() {
        root.retain(|key, _| {
            matches!(
                key.as_str(),
                "report" | "currentQuotas" | "menuBarQuotaOptions"
            )
        });
    }
    report
}

fn argument<T: DeserializeOwned>(params: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(params.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|_| format!("插件参数 {key} 无效"))
}
fn value(result: impl serde::Serialize) -> Result<Value, String> {
    serde_json::to_value(result).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn plugin_authorize_event(
    app: AppHandle,
    id: String,
    event: String,
) -> Result<(), String> {
    let permission = event_permission(&event).ok_or("不支持的宿主事件")?;
    app.state::<crate::plugins::PluginState>()
        .host
        .lock()
        .await
        .authorize(&id, permission)
}

fn request_limit(method: &str) -> usize {
    if method == "usage.export-image" {
        // PNG 另按解码后的大小验收。这里只给 Base64 和限长文件名留出空间。
        crate::platform::MAX_EXPORT_IMAGE_BYTES.div_ceil(3) * 4 + 4096
    } else {
        zyglance_plugin_sdk::MAX_MESSAGE_BYTES
    }
}

#[test]
fn only_png_export_gets_encoding_overhead() {
    let encoded = crate::platform::MAX_EXPORT_IMAGE_BYTES.div_ceil(3) * 4;
    assert!(request_limit("usage.export-image") >= encoded + 256);
    assert_eq!(
        request_limit("usage.export"),
        zyglance_plugin_sdk::MAX_MESSAGE_BYTES
    );
}

#[tauri::command]
pub async fn plugin_capability(
    window: tauri::WebviewWindow,
    app: AppHandle,
    id: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    if serde_json::to_vec(&params)
        .map_err(|e| e.to_string())?
        .len()
        > request_limit(&method)
    {
        return Err("插件请求超过大小限制".into());
    }
    let state = app.state::<crate::plugins::PluginState>();
    // 同一插件的停用等待在途调用，其他插件不受慢查询或系统授权阻塞。
    let _admission = state.operations.enter().await?;
    let _operation = state.operations.for_plugin(&id).read_owned().await;
    let host = state.host.lock().await;
    if method == "display.items" {
        let items: crate::types::PopoverItems = argument(&params, "items")?;
        let usage = host.authorize(&id, "usage.settings").is_ok();
        let calendar = host.authorize(&id, "calendar.settings").is_ok();
        drop(host);
        if !usage && !calendar {
            return Err("插件未声明显示设置权限".into());
        }
        return value(crate::preferences::save(&app, |preferences| {
            let next = preferences
                .popover_items
                .get_or_insert_with(Default::default);
            if usage {
                next.codex = items.codex;
                next.claude = items.claude;
                next.claude_fable = items.claude_fable;
                next.antigravity = items.antigravity;
                next.today_tokens = items.today_tokens;
                next.vendors = items.vendors;
            }
            if calendar {
                next.calendar = items.calendar;
            }
        })?);
    }
    host.authorize(&id, permission(&method).ok_or("不支持的宿主能力")?)?;
    drop(host);
    let result = match method.as_str() {
        "preferences.read" => value(crate::preferences::snapshot(&app)),
        "usage.status" => value(crate::commands::snapshot(&app)),
        "usage.report" => Ok(display_report(value(
            crate::commands::report_snapshot(app.clone()).await?,
        )?)),
        "usage.history" => value(
            crate::commands::usage_history(
                app.clone(),
                argument(&params, "start")?,
                argument(&params, "end")?,
                argument(&params, "knownRevision")?,
            )
            .await?,
        ),
        "usage.histogram" => value(
            crate::commands::usage_histogram(
                app.clone(),
                argument(&params, "boundaries")?,
                argument(&params, "vendors")?,
                argument(&params, "knownRevision")?,
            )
            .await?,
        ),
        "usage.speeds" => value(
            crate::commands::usage_speeds(
                app.clone(),
                argument(&params, "start")?,
                argument(&params, "end")?,
            )
            .await?,
        ),
        "usage.annual" => value(
            crate::commands::usage_annual(
                app.clone(),
                argument(&params, "year")?,
                argument(&params, "timeZone")?,
                argument(&params, "vendors")?,
                argument(&params, "knownRevision")?,
            )
            .await?,
        ),
        "usage.lan-peers" => value(crate::commands::lan_peers(app.clone()).await?),
        "usage.lan-peer-save" => {
            value(crate::commands::save_lan_peer(app.clone(), argument(&params, "peer")?).await?)
        }
        "usage.lan-peer-remove" => {
            value(crate::commands::remove_lan_peer(app.clone(), argument(&params, "id")?).await?)
        }
        "usage.lan-peer-test" => value(
            crate::commands::test_lan_peer(
                app.clone(),
                argument(&params, "id")?,
                argument(&params, "year")?,
                argument(&params, "timeZone")?,
            )
            .await?,
        ),
        "usage.export" => {
            value(crate::commands::export_usage_csv(app.clone(), argument(&params, "csv")?).await?)
        }
        "usage.export-image" => value(
            crate::commands::export_usage_image(
                app.clone(),
                argument(&params, "pngBase64")?,
                argument(&params, "year")?,
            )
            .await?,
        ),
        "usage.refresh" => {
            crate::commands::refresh(app.clone()).await?;
            Ok(Value::Null)
        }
        "usage.quota-fetch" => value(crate::preferences::set_quota_fetch_enabled(
            &app,
            argument(&params, "enabled")?,
        )?),
        "usage.rules" => value(
            crate::preferences::set_display_rules(app.clone(), argument(&params, "rules")?).await?,
        ),
        "usage.menu" => value(
            crate::preferences::set_menu_bar_items(app.clone(), argument(&params, "items")?)
                .await?,
        ),
        "usage.period" => value(
            crate::preferences::set_menu_bar_quota_period(
                app.clone(),
                argument(&params, "vendor")?,
                argument(&params, "period")?,
            )
            .await?,
        ),
        "usage.dashboard" => value(
            crate::preferences::set_dashboard_items(app.clone(), argument(&params, "items")?)
                .await?,
        ),
        "usage.sources" => value(
            crate::preferences::set_disabled_agents(
                app.clone(),
                argument(&params, "disabledAgents")?,
            )
            .await?,
        ),
        "calendar.events" => value(
            crate::platform::calendar_events(
                argument(&params, "start")?,
                argument(&params, "end")?,
                argument(&params, "requestAccess")?,
            )
            .await?,
        ),
        "calendar.settings" => value(
            crate::preferences::set_calendar_preferences(
                app.clone(),
                argument(&params, "options")?,
            )
            .await?,
        ),
        "system.snapshot" => {
            let s = crate::system_monitor::snapshot(&app);
            Ok(json!({"cpu":s.cpu,"gpu":s.gpu,"ram":s.ram,"upload":s.upload,"download":s.download}))
        }
        "system.memory" => {
            // 原生窗口隐藏不一定触发 DOM visibilitychange；在采样入口再次检查。
            if !window.is_visible().map_err(|e| e.to_string())?
                || window.is_minimized().map_err(|e| e.to_string())?
            {
                return Ok(json!({"ram":null,"swapUsedBytes":null,"programs":null}));
            }
            let s = tauri::async_runtime::spawn_blocking(
                quotanest_collector::platform::system_monitor::memory_snapshot,
            )
            .await
            .map_err(|e| format!("读取内存失败：{e}"))?;
            let programs = s.programs.map(|items| {
                items
                    .into_iter()
                    .map(|item| json!({"name":item.name,"bytes":item.bytes}))
                    .collect::<Vec<_>>()
            });
            Ok(json!({"ram":s.ram,"swapUsedBytes":s.swap_used_bytes,"programs":programs}))
        }
        "system.menu" => value(
            crate::preferences::set_menu_bar_system_items(app.clone(), argument(&params, "items")?)
                .await?,
        ),
        "system.network-length" => value(
            crate::preferences::set_menu_bar_network_length(
                app.clone(),
                argument(&params, "direction")?,
                argument(&params, "length")?,
            )
            .await?,
        ),
        "notch.status" => value(crate::notch_settings::notch_status().await?),
        "notch.settings" => value(
            crate::notch_settings::set_notch_settings(
                app.clone(),
                argument(&params, "options")?,
                argument(&params, "hidden")?,
                argument(&params, "loginChange")?,
            )
            .await?,
        ),
        "notifications.status" => value(crate::notifications::status(&app, false).await),
        "notifications.send" => {
            let request: crate::types::NotificationRequest =
                serde_json::from_value(params).map_err(|_| "插件通知参数无效".to_string())?;
            value(crate::notifications::dispatch(&app, &id, request).await?)
        }
        "window.settings" => {
            crate::commands::open_settings(app.clone()).await?;
            Ok(Value::Null)
        }
        _ => Err("不支持的宿主能力".into()),
    }?;
    if serde_json::to_vec(&result)
        .map_err(|e| e.to_string())?
        .len()
        > zyglance_plugin_sdk::MAX_MESSAGE_BYTES
    {
        return Err("插件响应超过大小限制".into());
    }
    Ok(result)
}
