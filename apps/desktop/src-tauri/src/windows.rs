//! 三个窗口的行为：谁失焦就隐藏、谁关窗只隐藏、窗口全关了进程也不退。
//!
//! 窗口本身在 `tauri.conf.json` 里声明，**三个都是 `visible: false`**——
//! 进程起来时用户只该看见一个托盘图标。
//!
//! 「窗口全关不退出」由 `lib.rs` 的 `RunEvent::ExitRequested` 兜住：这里三个窗口
//! 从不真的关闭（关窗请求一律 `prevent_close` 再隐藏），但 tauri 默认「最后一个窗口
//! 关掉就退出」这条仍然要显式挡掉，否则以后多加一个真会关的窗口就会把进程带走。
//!
//! # 托盘弹窗的经典双触发
//!
//! 「弹窗可见时点托盘图标应当收起它」这件事，**光靠 `is_visible()` 判不出来**：
//! 点托盘的第一个后果是弹窗失焦，[`on_window_event`] 当场把它 `hide()` 掉；
//! 等托盘的鼠标抬起事件到达 [`toggle_popover`] 时，弹窗已经不可见了，
//! 于是「切换」退化成「无论如何都显示」——用户看到的是点了没反应、关不掉。
//!
//! 修法是记一个「上次因失焦而隐藏的时刻」（[`LAST_FOCUS_HIDE`]）：托盘点击若紧跟在
//! 它后面 [`REOPEN_GUARD`] 以内，就认定这一次隐藏正是本次点击造成的，直接返回、不再显示。
//! 时间戳**用掉即清**，否则同一个戳会把紧接着的第二次真点击也挡掉。
//!
//! 代价是一个已知的误判：在别处点一下让弹窗收起、再在 300 毫秒内去点托盘，这一下会被吞掉，
//! 得再点一次。另一种顺序也一样：若某个平台上托盘的抬起事件先于失焦到达，[`toggle_popover`]
//! 自己 `hide()` 也会触发一次失焦回调留下时间戳，于是「点托盘收起后立刻再点托盘重开」同样被吞一次。
//! 两种顺序下弹窗都既关得掉也打得开，最坏只多点一次。用时间换的是「关得掉」，两害相权取轻。

use std::sync::Mutex;
use std::time::{Duration, Instant};

use tauri::tray::TrayIconEvent;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition, Rect, WebviewWindow,
    Window, WindowEvent,
};
use tauri_plugin_positioner::WindowExt;

use crate::platform;

/// 托盘弹窗。
pub const POPOVER: &str = "popover";

/// 托盘弹窗显示或切换屏幕后广播最新逻辑高度上限的事件名。
pub const EVENT_POPOVER_SHOWN: &str = "popover-shown";

/// 额度与用量主界面。
pub const MAIN: &str = "main";

/// 设置（这一版是空壳）。
pub const SETTINGS: &str = "settings";

/// 判定「这次隐藏是本次托盘点击造成的」的时间窗，见模块文档。
///
/// 取 300 毫秒：失焦与鼠标抬起之间只隔几个事件循环轮次，实测远小于它；
/// 再大就会吞掉用户有意的连点。
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// 弹窗默认最大逻辑高度（读取不到显示器信息时的兜底）。
const DEFAULT_POPOVER_MAX_HEIGHT: u32 = 720;

/// 弹窗最小可用逻辑高度，避免极小窗口或异常读数把面板压成零。
const MIN_POPOVER_HEIGHT: f64 = 240.0;

/// 弹窗与托盘／屏幕边缘保留的逻辑间距。
const POPOVER_TRAY_GAP_LOGICAL: f64 = 4.0;
const POPOVER_EDGE_MARGIN_LOGICAL: f64 = 8.0;
const POPOVER_BOTTOM_MARGIN_LOGICAL: f64 = 20.0;

/// 上一次**因失焦**而隐藏弹窗的时刻。手动 `hide()`（例如「退出」前）不记。
static LAST_FOCUS_HIDE: Mutex<Option<Instant>> = Mutex::new(None);

/// 最近一次托盘图标事件的物理坐标矩形，用于在多显示器下精准锁定目标屏幕。
static LAST_TRAY_RECT: Mutex<Option<TrayRect>> = Mutex::new(None);

/// 托盘图标在桌面坐标系中的物理像素矩形。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrayRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 弹窗所在屏幕的物理几何信息（左上角原点、Y 轴向下，与 Tauri `Monitor` 一致）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopoverScreenMetrics {
    pub monitor_x: i32,
    pub monitor_y: i32,
    pub monitor_width: u32,
    pub monitor_height: u32,
    pub work_x: i32,
    pub work_y: i32,
    pub work_width: u32,
    pub work_height: u32,
    pub scale_factor: f64,
}

impl PopoverScreenMetrics {
    fn from_monitor(monitor: &Monitor) -> Self {
        let pos = monitor.position();
        let size = monitor.size();
        let work = monitor.work_area();
        Self {
            monitor_x: pos.x,
            monitor_y: pos.y,
            monitor_width: size.width,
            monitor_height: size.height,
            work_x: work.position.x,
            work_y: work.position.y,
            work_width: work.size.width,
            work_height: work.size.height,
            scale_factor: monitor.scale_factor().max(0.5),
        }
    }
}

/// 取一把不怕中毒的锁：一次 panic 不该让托盘从此点不动。
fn last_focus_hide() -> std::sync::MutexGuard<'static, Option<Instant>> {
    LAST_FOCUS_HIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn last_tray_rect() -> Option<TrayRect> {
    *LAST_TRAY_RECT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn record_rect(rect: Rect) {
    // tray-icon 发出的是物理像素坐标，与 tauri-plugin-positioner 口径保持一致。
    let position = rect.position.to_physical::<f64>(1.0);
    let size = rect.size.to_physical::<f64>(1.0);
    *LAST_TRAY_RECT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(TrayRect {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    });
}

/// 记录托盘图标最新矩形，供多屏弹窗定位与高度约束复用。
pub fn record_tray_event(event: &TrayIconEvent) {
    match event {
        TrayIconEvent::Click { rect, .. }
        | TrayIconEvent::Enter { rect, .. }
        | TrayIconEvent::Leave { rect, .. }
        | TrayIconEvent::Move { rect, .. } => record_rect(*rect),
        _ => {}
    }
}

/// 计算挂在顶部菜单栏下方时的有效顶部起点（逻辑像素）。
///
/// macOS 副屏（尤其是内建刘海屏）的 `work_area` 常与整屏等高、未扣除菜单栏高度；
/// 当 `work_top` 贴近屏幕顶边时，使用 `min_top_inset_logical` 兜底，避免头部被菜单栏遮挡。
fn top_anchor_logical(
    screen: PopoverScreenMetrics,
    tray: Option<TrayRect>,
    min_top_inset_logical: f64,
) -> f64 {
    let scale = screen.scale_factor.max(0.5);
    let mon_top = screen.monitor_y as f64 / scale;
    let work_top = screen.work_y as f64 / scale;
    let tray_bottom = tray.and_then(|rect| {
        let bottom = (rect.y + rect.height) / scale;
        // 仅采信落在本屏顶部区域内的托盘矩形，避免跨屏切换瞬间的旧坐标污染。
        (bottom >= mon_top && bottom <= mon_top + 80.0).then_some(bottom)
    });
    let menu_bottom = if work_top <= mon_top + 1.0 {
        work_top.max(mon_top + min_top_inset_logical)
    } else {
        work_top
    };
    let base = tray_bottom.map_or(menu_bottom, |bottom| bottom.max(menu_bottom));
    base + POPOVER_TRAY_GAP_LOGICAL
}

/// 计算当前屏幕允许的弹窗最大逻辑高度，确保顶部标题栏与底部操作栏始终完整可见。
pub fn popover_max_height_logical(
    screen: PopoverScreenMetrics,
    tray: Option<TrayRect>,
    anchor_top: bool,
    min_top_inset_logical: f64,
) -> u32 {
    let scale = screen.scale_factor.max(0.5);
    let work_top = screen.work_y as f64 / scale;
    let work_height = screen.work_height as f64 / scale;
    let work_bottom = work_top + work_height;

    let available = if anchor_top {
        let top = top_anchor_logical(screen, tray, min_top_inset_logical);
        work_bottom - top - POPOVER_BOTTOM_MARGIN_LOGICAL
    } else {
        work_height - POPOVER_BOTTOM_MARGIN_LOGICAL - POPOVER_EDGE_MARGIN_LOGICAL
    };
    available.floor().max(MIN_POPOVER_HEIGHT) as u32
}

/// 计算弹窗在目标屏幕工作区内的安全物理坐标，禁止越出菜单栏或屏幕底边。
pub fn popover_position_physical(
    screen: PopoverScreenMetrics,
    tray: TrayRect,
    window_width_px: f64,
    window_height_px: f64,
    anchor_top: bool,
    min_top_inset_logical: f64,
) -> PhysicalPosition<i32> {
    let scale = screen.scale_factor.max(0.5);
    let edge_px = POPOVER_EDGE_MARGIN_LOGICAL * scale;
    let gap_px = POPOVER_TRAY_GAP_LOGICAL * scale;
    let bottom_margin_px = POPOVER_BOTTOM_MARGIN_LOGICAL * scale;

    let work_left = screen.work_x as f64;
    let work_right = work_left + screen.work_width as f64;
    let work_top = screen.work_y as f64;
    let work_bottom = work_top + screen.work_height as f64;

    let centered_x = tray.x + tray.width / 2.0 - window_width_px / 2.0;
    let min_x = work_left + edge_px;
    let max_x = work_right - window_width_px - edge_px;
    let x = if max_x < min_x {
        work_left
    } else {
        centered_x.clamp(min_x, max_x)
    };

    let y = if anchor_top {
        let top_floor = top_anchor_logical(screen, Some(tray), min_top_inset_logical) * scale;
        let max_y = (work_bottom - bottom_margin_px - window_height_px).max(top_floor);
        top_floor.min(max_y)
    } else {
        let above = tray.y - window_height_px - gap_px;
        let preferred = if above < work_top + edge_px {
            tray.y + tray.height + gap_px
        } else {
            above
        };
        let min_y = work_top + edge_px;
        let max_y = (work_bottom - edge_px - window_height_px).max(min_y);
        preferred.clamp(min_y, max_y)
    };

    PhysicalPosition::new(x.round() as i32, y.round() as i32)
}

fn target_monitor_for_popover(window: &WebviewWindow, tray: Option<TrayRect>) -> Option<Monitor> {
    if let Some(rect) = tray {
        let center_x = rect.x + rect.width / 2.0;
        let center_y = rect.y + rect.height / 2.0;
        if let Ok(Some(monitor)) = window.monitor_from_point(center_x, center_y) {
            return Some(monitor);
        }
    }
    window.current_monitor().ok().flatten()
}

fn apply_popover_position(
    window: &WebviewWindow,
    screen: Option<PopoverScreenMetrics>,
    tray: Option<TrayRect>,
    logical_width: f64,
    logical_height: f64,
) {
    if let (Some(screen), Some(tray)) = (screen, tray) {
        let scale = screen.scale_factor.max(0.5);
        let position = popover_position_physical(
            screen,
            tray,
            logical_width * scale,
            logical_height * scale,
            platform::POPOVER_ANCHOR_TOP,
            platform::POPOVER_TOP_INSET_LOGICAL,
        );
        let _ = window.set_position(position);
    } else {
        let _ = window.move_window_constrained(platform::tray_position());
    }
}

/// 记下「刚刚因失焦隐藏」。
///
/// 与 [`hidden_by_this_click`] 是双触发防线的两半，公开只为 `tests/tray_toggle.rs`
/// 能不起 GUI 就把这条判定钉住——托盘点击本身没法在测试里模拟。
pub fn mark_focus_hide() {
    *last_focus_hide() = Some(Instant::now());
}

/// 这次托盘点击是不是正是把弹窗收起来的那一下。命中就把戳清掉，见模块文档。
pub fn hidden_by_this_click() -> bool {
    let mut last = last_focus_hide();
    match *last {
        Some(at) if at.elapsed() < REOPEN_GUARD => {
            *last = None;
            true
        }
        _ => false,
    }
}

/// 托盘左键：显示的就隐藏，隐藏的就挂到托盘位置再显示。
///
/// 「显示的」这一路**不只看 `is_visible()`**——点托盘时弹窗已经先因失焦被隐藏了，
/// 所以还要认那条刚刚发生的失焦隐藏，见模块文档「托盘弹窗的经典双触发」。
pub fn toggle_popover(app: &AppHandle) {
    let Some(window) = app.get_webview_window(POPOVER) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else if !hidden_by_this_click() {
        show_popover(app);
    }
}

/// 把弹窗挂到托盘图标的位置并显示。第二个实例起来时也走这里。
///
/// 显示前先按目标显示器可用高度夹紧窗口尺寸，再定位并显示，避免从外接大屏切到
/// 本机小屏时窗口高度超过屏幕导致标题栏被菜单栏遮挡或底部按钮掉出屏幕。
pub fn show_popover(app: &AppHandle) {
    let Some(window) = app.get_webview_window(POPOVER) else {
        return;
    };
    // 这是一次明确的「打开」，之前那条失焦隐藏的记录到此作废：
    // 留着它只会让紧随其后的一次托盘点击被当成双触发吞掉。
    *last_focus_hide() = None;

    let tray = last_tray_rect();
    let monitor = target_monitor_for_popover(&window, tray);
    let screen = monitor.as_ref().map(PopoverScreenMetrics::from_monitor);
    let max_height = screen.map_or(DEFAULT_POPOVER_MAX_HEIGHT, |metrics| {
        popover_max_height_logical(
            metrics,
            tray,
            platform::POPOVER_ANCHOR_TOP,
            platform::POPOVER_TOP_INSET_LOGICAL,
        )
    });

    let scale = window
        .scale_factor()
        .ok()
        .or_else(|| screen.map(|metrics| metrics.scale_factor))
        .unwrap_or(1.0)
        .max(0.5);
    let current = window
        .inner_size()
        .ok()
        .map(|size| size.to_logical::<f64>(scale))
        .unwrap_or(LogicalSize::new(520.0, 440.0));
    let clamped_height = current.height.min(f64::from(max_height));
    if clamped_height + 0.5 < current.height {
        let _ = window.set_size(LogicalSize::new(current.width, clamped_height));
    }

    apply_popover_position(&window, screen, tray, current.width, clamped_height);
    let _ = window.show();
    let _ = window.set_focus();
    let _ = app.emit_to(POPOVER, EVENT_POPOVER_SHOWN, max_height);
}

/// 按当前目标显示器可用高度调整弹窗高度并重新约束位置，返回本次生效的最大逻辑高度。
#[tauri::command]
pub async fn fit_popover_height(app: AppHandle, height: f64) -> Result<u32, String> {
    let Some(window) = app.get_webview_window(POPOVER) else {
        return Ok(DEFAULT_POPOVER_MAX_HEIGHT);
    };
    let tray = last_tray_rect();
    let monitor = target_monitor_for_popover(&window, tray);
    let screen = monitor.as_ref().map(PopoverScreenMetrics::from_monitor);
    let max_height = screen.map_or(DEFAULT_POPOVER_MAX_HEIGHT, |metrics| {
        popover_max_height_logical(
            metrics,
            tray,
            platform::POPOVER_ANCHOR_TOP,
            platform::POPOVER_TOP_INSET_LOGICAL,
        )
    });

    let desired = if height.is_finite() && height > 0.0 {
        height.ceil()
    } else {
        f64::from(max_height)
    };
    let target_height = desired.min(f64::from(max_height)).max(1.0);
    let scale = window
        .scale_factor()
        .ok()
        .or_else(|| screen.map(|metrics| metrics.scale_factor))
        .unwrap_or(1.0)
        .max(0.5);
    let current = window
        .inner_size()
        .map_err(|error| error.to_string())?
        .to_logical::<f64>(scale);
    if (current.height - target_height).abs() >= 0.5 {
        window
            .set_size(LogicalSize::new(current.width, target_height))
            .map_err(|error| error.to_string())?;
    }
    if window.is_visible().unwrap_or(false) || tray.is_some() {
        apply_popover_position(&window, screen, tray, current.width, target_height);
    }
    Ok(max_height)
}

/// 窗口事件的总入口，挂在 `tauri::Builder::on_window_event` 上。
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    match (window.label(), event) {
        // 弹窗失焦即隐藏：它没有边框也没有关闭按钮，点别处就是「收起来」。
        // 记下时刻，好让紧随其后的托盘点击认出「是我刚把它收起来的」。
        (POPOVER, WindowEvent::Focused(false)) => {
            let _ = window.hide();
            mark_focus_hide();
        }
        // 主界面与设置点关闭只是隐藏：采集要继续跑，下次打开还是同一个窗口。
        (MAIN | SETTINGS, WindowEvent::CloseRequested { api, .. }) => {
            api.prevent_close();
            let _ = window.hide();
            let app = window.app_handle();
            let has_window = [MAIN, SETTINGS].iter().any(|label| {
                app.get_webview_window(label).is_some_and(|window| {
                    window.is_visible().unwrap_or(true) || window.is_minimized().unwrap_or(false)
                })
            });
            platform::apply_activation_policy(app, has_window);
        }
        _ => {}
    }
}
