//! **本 crate 里唯一允许写 `cfg` 的文件。**
//!
//! 桌面壳的平台差异全在这里收口；别处出现 `cfg` 就是把差异漏出去了，
//! 验收有一条扫描盯着：
//!
//! ```sh
//! grep -rn 'cfg(' apps/desktop/src-tauri/src | grep -v platform.rs   # 必须为空
//! ```
//!
//! 与 collector 的 `platform/` 是同一条规矩，只是那边收的是路径与进程，这边收的是外观。

use quotanest_core::domain::compact_summary::CompactSummary;
use tauri::AppHandle;
use tauri_plugin_positioner::Position;

/// 单次最多读取日历网格覆盖的 42 天及边缘时区余量。
pub fn validate_calendar_range(start: f64, end: f64) -> Result<(), String> {
    if !start.is_finite() || !end.is_finite() || start >= end || end - start > 45.0 * 86_400_000.0 {
        return Err("日历读取范围无效，最多读取 45 天".into());
    }
    // 支持 1900 至 2100 年的月历，拒绝异常远的原生查询。
    if start < -2_208_988_800_000.0 || end > 4_133_980_800_000.0 {
        return Err("日历支持 1900 至 2100 年".into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn quotanest_calendar_read(
        start: f64,
        end: f64,
        request_access: bool,
        reply: extern "C" fn(*const std::ffi::c_char, *mut std::ffi::c_void),
        context: *mut std::ffi::c_void,
    );
}

#[cfg(target_os = "macos")]
extern "C" fn calendar_reply(json: *const std::ffi::c_char, context: *mut std::ffi::c_void) {
    // Swift 保证只回调一次；原生字符串只在此回调中有效。
    let sender = unsafe { Box::from_raw(context.cast::<tokio::sync::oneshot::Sender<String>>()) };
    let text = if json.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned()
    };
    let _ = sender.send(text);
}

#[tauri::command]
pub async fn calendar_events(
    start: f64,
    end: f64,
    request_access: bool,
) -> Result<crate::types::CalendarSnapshot, String> {
    validate_calendar_range(start, end)?;
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let context = Box::into_raw(Box::new(sender)).cast();
        // Swift 异步读取及回调，无阻塞主线程，不输出任何日程信息到日志。
        unsafe { quotanest_calendar_read(start, end, request_access, calendar_reply, context) };
        let json = receiver.await.map_err(|_| "日历读取被中断".to_string())?;
        serde_json::from_str(&json).map_err(|_| "日历返回的数据格式无效".into())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = request_access;
        Ok(crate::types::CalendarSnapshot {
            access: crate::types::CalendarAccess::Unsupported,
            events: Vec::new(),
            error: None,
            truncated: false,
        })
    }
}

pub const IS_MAC: bool = cfg!(target_os = "macos");

pub fn supports_summary() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

pub fn supports_widgets() -> bool {
    cfg!(target_os = "macos")
}

/// 即使数值未改变也检测 Explorer 重启和任务栏重排。
pub fn refresh_taskbar(app: &AppHandle) {
    #[cfg(target_os = "windows")]
    crate::presentations::update_menu(app);
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

/// macOS 使用中文应用菜单，其他平台继续采用现有窗口菜单。
pub fn install_application_menu(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    crate::app_menu::install(app)?;
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(())
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn quotanest_set_monitor(
        status_item: *const std::ffi::c_void,
        content: *const std::ffi::c_char,
    ) -> bool;
    fn quotanest_reload_widget();
}

pub fn reload_widget() {
    #[cfg(target_os = "macos")]
    // 无参数、无返回内存，Swift 仅向 WidgetKit 请求刷新。
    unsafe {
        quotanest_reload_widget();
    }
}

#[cfg(target_os = "windows")]
#[path = "windows_taskbar.rs"]
mod windows_taskbar;

#[cfg(target_os = "windows")]
#[path = "windows_accessibility.rs"]
mod windows_accessibility;

#[cfg(target_os = "windows")]
#[path = "windows_layout.rs"]
mod windows_layout;

pub fn update_menu(app: &AppHandle, summary: &CompactSummary) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let app_handle = app.clone();
        let summary = summary.clone();
        if let Err(error) = app.run_on_main_thread(move || {
            let prefs = crate::plugins::menu_preferences(
                &app_handle,
                crate::preferences::snapshot(&app_handle).preferences,
            );
            let content = crate::system_monitor::menu_content(
                &summary,
                &prefs,
                &crate::system_monitor::snapshot(&app_handle),
            );
            #[cfg(target_os = "macos")]
            if let Some(tray) = app_handle.tray_by_id(crate::tray::TRAY_ID) {
                let result = if content.mask != 0 {
                    let text = std::ffi::CString::new(
                        serde_json::to_string(&content).expect("菜单文本可序列化"),
                    )
                    .expect("JSON 不含 NUL");
                    tray.with_inner_tray_icon(move |inner| {
                        if let Some(item) = inner.ns_status_item() {
                            // 同步复制文本；Swift 绘制回调不保留 Rust 指针。
                            if !unsafe {
                                quotanest_set_monitor(
                                    &*item as *const _ as *const std::ffi::c_void,
                                    text.as_ptr(),
                                )
                            } {
                                eprintln!("[tray] 菜单栏摘要绘制失败");
                            }
                        }
                    })
                } else {
                    tray.set_icon_with_as_template(
                        Some(crate::tray::default_icon(&app_handle)),
                        true,
                    )
                };
                if let Err(error) = result {
                    eprintln!("[tray] 更新图标失败：{error}");
                }
                let _ =
                    tray.set_tooltip(Some(if content.mask != 0 || !prefs.quota_fetch_enabled {
                        &content.tooltip
                    } else {
                        "QuotaNest"
                    }));
            }
            #[cfg(target_os = "windows")]
            windows_taskbar::update(&app_handle, content);
        }) {
            eprintln!("[tray] 主线程调度失败：{error}");
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = (app, summary);
}

/// 弹窗挂到托盘图标的哪一侧。
///
/// macOS 的菜单栏在屏幕顶上，弹窗挂在图标**下方**；Windows 的任务栏在底下，
/// 弹窗挂在图标**上方**（`TrayCenter` 算的就是 `tray_y - 窗口高`，顶到屏幕外时
/// 插件自己翻到下面去）。Linux 的托盘位置各家桌面环境不一，按 Windows 那一侧算。
pub fn tray_position() -> Position {
    #[cfg(target_os = "macos")]
    {
        Position::TrayBottomCenter
    }
    #[cfg(not(target_os = "macos"))]
    {
        Position::TrayCenter
    }
}

/// 弹窗是否挂在顶部托盘下方（macOS 菜单栏在顶部，Windows/Linux 任务栏默认在底部）。
pub const POPOVER_ANCHOR_TOP: bool = cfg!(target_os = "macos");

/// 副屏 `work_area` 未扣除顶部菜单栏（如 macOS 内建刘海屏）时的保守顶部逻辑预留高度。
pub const POPOVER_TOP_INSET_LOGICAL: f64 = if cfg!(target_os = "macos") { 44.0 } else { 0.0 };

/// 托盘图标要不要按「模板图标」渲染。
///
/// macOS 的模板图标只取 alpha 通道，由系统按浅色 / 深色菜单栏自动反色，
/// 图标保留透明底即可，RGB 颜色不参与模板渲染。其它平台原样显示 logo。
pub fn tray_icon_is_template() -> bool {
    cfg!(target_os = "macos")
}

/// macOS 普通窗口打开时进入 Dock 与 ⌘Tab；无窗口时按常驻偏好显示。
pub fn apply_activation_policy(app: &AppHandle, show_in_dock: bool) {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        let always_show = app
            .try_state::<crate::preferences::PreferencesState>()
            .and_then(|state| {
                state
                    .value
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .notch
                    .show_dock_icon
            });
        let show_in_dock = crate::notch_settings::dock_icon_visible(show_in_dock, always_show);
        let policy = if show_in_dock {
            tauri::ActivationPolicy::Regular
        } else {
            tauri::ActivationPolicy::Accessory
        };
        if let Err(error) = app.set_activation_policy(policy) {
            eprintln!("[desktop] 设不上窗口激活策略：{error}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, show_in_dock);
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn quotanest_notch_command(
        json: *const std::ffi::c_char,
        reply: extern "C" fn(*const std::ffi::c_char, *mut std::ffi::c_void),
        context: *mut std::ffi::c_void,
    );
}

pub async fn notch_command(
    command: serde_json::Value,
) -> Result<crate::types::NotchSnapshot, String> {
    #[cfg(target_os = "macos")]
    {
        let json = std::ffi::CString::new(command.to_string()).map_err(|_| "刘海设置格式无效")?;
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let context = Box::into_raw(Box::new(sender)).cast();
        // Swift 在返回前复制输入；回调的所有权规则与日历桥接一致。
        unsafe { quotanest_notch_command(json.as_ptr(), calendar_reply, context) };
        let text = receiver.await.map_err(|_| "刘海操作被中断")?;
        #[derive(serde::Deserialize)]
        struct Reply {
            status: crate::types::NotchSnapshot,
            error: Option<String>,
        }
        let result: Reply = serde_json::from_str(&text).map_err(|_| "刘海状态格式无效")?;
        if let Some(error) = result.error {
            return Err(error);
        }
        Ok(result.status)
    }
    #[cfg(not(target_os = "macos"))]
    {
        if command["operation"] == "apply" {
            return Err("隐藏刘海功能仅支持 macOS".into());
        }
        Ok(crate::types::NotchSnapshot {
            platform_supported: false,
            supported: false,
            hidden: false,
            can_switch: false,
            display_name: "此平台不支持".into(),
            current_mode: "—".into(),
            target_mode: None,
            launch_at_login: false,
            login_requires_approval: false,
            error: None,
        })
    }
}

pub fn apply_notch_window_options(
    app: &AppHandle,
    options: &crate::types::NotchPreferences,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use tauri::Manager;
        if let Some(tray) = app.tray_by_id(crate::tray::TRAY_ID) {
            tray.set_visible(options.show_menu_bar_icon)
                .map_err(|e| e.to_string())?;
        }
        for label in [crate::windows::MAIN, crate::windows::SETTINGS] {
            if let Some(window) = app.get_webview_window(label) {
                window
                    .set_always_on_top(options.window_always_on_top)
                    .map_err(|e| e.to_string())?;
            }
        }
        let visible = [crate::windows::MAIN, crate::windows::SETTINGS]
            .iter()
            .any(|label| {
                app.get_webview_window(label).is_some_and(|window| {
                    window.is_visible().unwrap_or(true) || window.is_minimized().unwrap_or(false)
                })
            });
        apply_activation_policy(app, visible);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, options);
    Ok(())
}

/// Dock 点击恢复普通窗口；平台专属 RunEvent 同样收口在本文件。
pub fn on_run_event(app: &AppHandle, event: &tauri::RunEvent) {
    #[cfg(target_os = "windows")]
    if matches!(event, tauri::RunEvent::Exit) {
        windows_taskbar::close(app);
    }
    #[cfg(target_os = "macos")]
    if let tauri::RunEvent::Opened { urls } = event {
        for url in urls {
            if let Some(kind) = crate::widget_settings::parse_widget_url(url.as_str()) {
                crate::widget_settings::open(app, kind);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if matches!(event, tauri::RunEvent::Reopen { .. }) {
        use tauri::Manager;
        let label = if app
            .get_webview_window(crate::windows::MAIN)
            .is_some_and(|window| {
                window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false)
            }) {
            crate::windows::MAIN
        } else if app
            .get_webview_window(crate::windows::SETTINGS)
            .is_some_and(|window| {
                window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false)
            })
        {
            crate::windows::SETTINGS
        } else {
            crate::windows::MAIN
        };
        if let Err(error) = crate::commands::show(app, label) {
            eprintln!("[desktop] Dock 恢复窗口失败：{error}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, event);
}

#[cfg(all(test, target_os = "macos"))]
mod menu_tests {
    use crate::system_monitor::{quota_level_bits as menu_level, quota_text as percentage};
    use quotanest_core::domain::{
        compact_summary::{CompactWindow, quota_level, remaining_pct_int},
        quota_alerts::DEFAULT_QUOTA_THRESHOLDS,
    };

    #[test]
    fn quota_warning_uses_color_without_punctuation() {
        for (remaining, color) in [(21.0, 0), (20.0, 1), (18.0, 1), (0.0, 2)] {
            let mut window = CompactWindow {
                remaining_pct: remaining,
                remaining_pct_int: remaining_pct_int(remaining),
                level: quota_level(remaining, &DEFAULT_QUOTA_THRESHOLDS),
                observed_at: 0,
                reset_at: None,
                stale: false,
            };
            assert_eq!(
                percentage(Some(&window)),
                format!("{}%", window.remaining_pct_int)
            );
            assert_eq!(menu_level(Some(&window)), color);
            window.stale = true;
            assert_eq!(
                percentage(Some(&window)),
                format!("{}%*", window.remaining_pct_int)
            );
        }
        assert_eq!(percentage(None), "—");
        assert_eq!(menu_level(None), 0);
    }
}

/// 以独占创建保存导出，保留已有文件；前端提供的内容不参与路径构造。
pub fn save_usage_csv(directory: &std::path::Path, csv: &str) -> Result<String, String> {
    use std::io::Write;
    if csv.len() > 10 * 1024 * 1024 {
        return Err("导出内容超过 10 MB，请缩小日期范围".into());
    }
    let name = format!(
        "QuotaNest-{}.csv",
        chrono::Utc::now().format("%Y%m%d-%H%M%S-%6f")
    );
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("无法创建导出文件：{error}"))?;
    file.write_all(b"\xef\xbb\xbf")
        .and_then(|()| file.write_all(csv.as_bytes()))
        .map_err(|error| format!("无法写入导出文件：{error}"))?;
    Ok(path.display().to_string())
}

const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
pub(crate) const MAX_EXPORT_IMAGE_BYTES: usize = 8 * 1024 * 1024;

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input
        .trim()
        .strip_prefix("data:image/png;base64,")
        .unwrap_or(input.trim());
    let mut bytes = Vec::with_capacity(trimmed.len() * 3 / 4);
    let mut buf = 0_u32;
    let mut bits = 0_u8;
    let mut saw_padding = false;
    for byte in trimmed.bytes() {
        if byte.is_ascii_whitespace() {
            continue;
        }
        if byte == b'=' {
            saw_padding = true;
            continue;
        }
        if saw_padding {
            return Err("图片数据编码无效".into());
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("图片数据编码无效".into()),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buf >> bits) as u8);
            if bytes.len() > MAX_EXPORT_IMAGE_BYTES {
                return Err("导出图片超过 8 MB 限制".into());
            }
        }
    }
    Ok(bytes)
}

/// 以独占创建保存 PNG 年度卡片图片；校验魔数与大小，文件名完全由宿主决定。
pub fn save_usage_image(
    directory: &std::path::Path,
    png_base64: &str,
    year: Option<i32>,
) -> Result<String, String> {
    use std::io::Write;
    let bytes = decode_base64(png_base64)?;
    if bytes.len() < PNG_SIGNATURE.len() || &bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err("导出内容不是有效的 PNG 图片".into());
    }
    let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%6f");
    let name = match year {
        Some(y) if (1970..=2100).contains(&y) => format!("QuotaNest-Annual-{y}-{timestamp}.png"),
        _ => format!("QuotaNest-Annual-{timestamp}.png"),
    };
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("无法创建图片文件：{error}"))?;
    file.write_all(&bytes)
        .map_err(|error| format!("无法写入图片文件：{error}"))?;
    Ok(path.display().to_string())
}

/// 使用系统默认浏览器打开由关于页固定清单解析的仓库地址。
pub fn open_repository_url(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = std::process::Command::new("rundll32.exe");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let status = command
            .status()
            .map_err(|e| format!("无法打开默认浏览器：{e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err("无法打开默认浏览器，请稍后重试".into())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = url;
        Err("当前系统暂不支持打开默认浏览器".into())
    }
}

/// 在 Finder 中打开宿主解析的插件安装目录。
#[cfg(target_os = "macos")]
pub fn open_plugin_directory(path: &std::path::Path) -> Result<(), String> {
    let status = std::process::Command::new("open")
        .arg(path)
        .status()
        .map_err(|error| format!("无法打开插件所在位置：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("无法打开插件所在位置，请稍后重试".into())
    }
}
#[cfg(not(target_os = "macos"))]
pub fn open_plugin_directory(_path: &std::path::Path) -> Result<(), String> {
    Err("当前系统暂不支持打开插件所在位置".into())
}

/// 平台本机通知状态快照。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeNotificationStatus {
    pub supported: bool,
    pub access: crate::types::NotificationAccess,
    pub error: Option<String>,
}

#[cfg(target_os = "macos")]
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeNotificationSendReply {
    sent: bool,
    error: Option<String>,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn quotanest_notification_status(
        request_access: bool,
        reply: extern "C" fn(*const std::ffi::c_char, *mut std::ffi::c_void),
        context: *mut std::ffi::c_void,
    );
    fn quotanest_notification_send(
        title: *const std::ffi::c_char,
        body: *const std::ffi::c_char,
        identifier: *const std::ffi::c_char,
        critical: bool,
        reply: extern "C" fn(*const std::ffi::c_char, *mut std::ffi::c_void),
        context: *mut std::ffi::c_void,
    );
}

#[cfg(target_os = "macos")]
extern "C" fn notification_reply(json: *const std::ffi::c_char, context: *mut std::ffi::c_void) {
    // Swift 保证只回调一次；原生字符串只在此回调期间有效。
    let sender = unsafe { Box::from_raw(context.cast::<tokio::sync::oneshot::Sender<String>>()) };
    let text = if json.is_null() {
        String::new()
    } else {
        unsafe { std::ffi::CStr::from_ptr(json) }
            .to_string_lossy()
            .into_owned()
    };
    let _ = sender.send(text);
}

/// 查询当前系统本机通知授权状态；`request_access` 为 true 时按需向系统申请通知权限。
pub async fn native_notification_status(request_access: bool) -> NativeNotificationStatus {
    #[cfg(target_os = "macos")]
    {
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let context = Box::into_raw(Box::new(sender)).cast();
        unsafe { quotanest_notification_status(request_access, notification_reply, context) };
        match receiver.await {
            Ok(json) => serde_json::from_str(&json).unwrap_or(NativeNotificationStatus {
                supported: false,
                access: crate::types::NotificationAccess::Unsupported,
                error: Some("系统通知返回的数据格式无效".into()),
            }),
            Err(_) => NativeNotificationStatus {
                supported: false,
                access: crate::types::NotificationAccess::Unsupported,
                error: Some("读取系统通知状态被中断".into()),
            },
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = request_access;
        NativeNotificationStatus {
            supported: true,
            access: crate::types::NotificationAccess::Authorized,
            error: None,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = request_access;
        NativeNotificationStatus {
            supported: false,
            access: crate::types::NotificationAccess::Unsupported,
            error: None,
        }
    }
}

/// 通过操作系统原生通知通道投递一条通知。
pub async fn native_notification_send(
    title: &str,
    body: &str,
    identifier: &str,
    critical: bool,
) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let c_title = std::ffi::CString::new(title.replace('\0', ""))
            .map_err(|_| "通知标题包含无效字符".to_string())?;
        let c_body = std::ffi::CString::new(body.replace('\0', ""))
            .map_err(|_| "通知内容包含无效字符".to_string())?;
        let c_id = std::ffi::CString::new(identifier.replace('\0', ""))
            .map_err(|_| "通知标识包含无效字符".to_string())?;
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let context = Box::into_raw(Box::new(sender)).cast();
        unsafe {
            quotanest_notification_send(
                c_title.as_ptr(),
                c_body.as_ptr(),
                c_id.as_ptr(),
                critical,
                notification_reply,
                context,
            )
        };
        let json = receiver
            .await
            .map_err(|_| "发送系统通知被中断".to_string())?;
        let reply: NativeNotificationSendReply =
            serde_json::from_str(&json).map_err(|_| "系统通知返回格式无效".to_string())?;
        if reply.sent {
            Ok(())
        } else {
            Err(reply
                .error
                .unwrap_or_else(|| "系统通知发送失败".to_string()))
        }
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (identifier, critical);
        let title = title.to_string();
        let body = body.to_string();
        let script = r#"
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
$xml.LoadXml('<toast><visual><binding template="ToastGeneric"><text></text><text></text></binding></visual></toast>')
$nodes = $xml.GetElementsByTagName('text')
$nodes.Item(0).AppendChild($xml.CreateTextNode($env:QUOTANEST_NOTIFY_TITLE)) | Out-Null
$nodes.Item(1).AppendChild($xml.CreateTextNode($env:QUOTANEST_NOTIFY_BODY)) | Out-Null
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
[Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('QuotaNest').Show($toast)
"#;
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(6),
            tokio::process::Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    script,
                ])
                .env("QUOTANEST_NOTIFY_TITLE", title)
                .env("QUOTANEST_NOTIFY_BODY", body)
                .output(),
        )
        .await
        .map_err(|_| "Windows 系统通知发送超时".to_string())?
        .map_err(|error| format!("无法调用 Windows 通知：{error}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err("Windows 系统通知发送失败".into())
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (title, body, identifier, critical);
        Err("当前系统暂不支持本机系统通知".into())
    }
}

/// 插件包平台标识，原生条件编译继续集中在本文件。
pub fn plugin_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// 后台插件使用管道通信，Windows 启动时无需创建控制台窗口。
pub fn plugin_command(executable: &std::path::Path) -> tokio::process::Command {
    let command = tokio::process::Command::new(executable);
    #[cfg(target_os = "windows")]
    let command = {
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut command = command;
        command.creation_flags(CREATE_NO_WINDOW);
        command
    };
    command
}

#[cfg(unix)]
pub fn make_plugin_executable(path: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| e.to_string())
}
#[cfg(not(unix))]
pub fn make_plugin_executable(_path: &std::path::Path) -> Result<(), String> {
    Ok(())
}

/// 只检查入口文件和执行位，不启动用户的命令。
pub fn executable_file(path: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

#[cfg(test)]
mod export_tests {
    use super::save_usage_csv;

    #[test]
    fn csv_export_preserves_existing_files_and_writes_utf8_bom() {
        let directory = std::env::temp_dir().join(format!(
            "quotanest-export-test-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        std::fs::create_dir(&directory).unwrap();
        let csv = "\"模型\",\"Token\"\r\n\"Codex\",\"123\"";
        let first = save_usage_csv(&directory, csv).unwrap();
        let second = save_usage_csv(&directory, "第二份").unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read(&first).unwrap(),
            [b"\xef\xbb\xbf".as_slice(), csv.as_bytes()].concat()
        );
        assert!(save_usage_csv(&directory.join("missing"), csv).is_err());
        assert!(save_usage_csv(&directory, &"a".repeat(10 * 1024 * 1024 + 1)).is_err());
    }
}
