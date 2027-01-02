//! 托盘图标：常驻，左键切换弹窗，**不做右键菜单**（设计图里没有）。
//!
//! 每个托盘事件都要先喂给 positioner 插件——弹窗的位置全靠它记下来的那份托盘矩形，
//! 漏喂一次，下次显示就只能落在系统给的默认位置上。

use tauri::image::Image;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

use crate::{platform, windows};

/// 托盘图标的 id，用于以后按 id 取回它换图标。
pub const TRAY_ID: &str = "quotanest";

/// QuotaNest 的透明底 Q 形 logo。macOS 按模板图标读取透明轮廓，由系统反色。
/// 构建期缩至菜单栏尺寸；进程内只解码一次，关闭摘要时直接复用。
const TRAY_ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tray-menu.png"));

struct DefaultTrayIcon(Image<'static>);

pub fn default_icon(app: &AppHandle) -> Image<'static> {
    app.state::<DefaultTrayIcon>().0.clone()
}

/// 建托盘图标。图标解不出来（PNG 坏了）时返回错误，由 `setup` 决定怎么收场。
pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let icon = Image::from_bytes(TRAY_ICON)?;
    app.manage(DefaultTrayIcon(icon));
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(default_icon(app))
        .icon_as_template(platform::tray_icon_is_template())
        .tooltip("QuotaNest")
        // 没有菜单，这一行只是把「左键弹菜单」这条平台默认行为显式关掉。
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
            windows::record_tray_event(&event);
            // 认「抬起」而不是「按下」：按下就切换会让一次点击在某些平台上触发两回。
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                windows::toggle_popover(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}
