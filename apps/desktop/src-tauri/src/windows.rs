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

use tauri::{AppHandle, Manager, Window, WindowEvent};
use tauri_plugin_positioner::WindowExt;

use crate::platform;

/// 托盘弹窗。
pub const POPOVER: &str = "popover";

/// 额度与用量主界面。
pub const MAIN: &str = "main";

/// 设置（这一版是空壳）。
pub const SETTINGS: &str = "settings";

/// 判定「这次隐藏是本次托盘点击造成的」的时间窗，见模块文档。
///
/// 取 300 毫秒：失焦与鼠标抬起之间只隔几个事件循环轮次，实测远小于它；
/// 再大就会吞掉用户有意的连点。
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// 上一次**因失焦**而隐藏弹窗的时刻。手动 `hide()`（例如「退出」前）不记。
static LAST_FOCUS_HIDE: Mutex<Option<Instant>> = Mutex::new(None);

/// 取一把不怕中毒的锁：一次 panic 不该让托盘从此点不动。
fn last_focus_hide() -> std::sync::MutexGuard<'static, Option<Instant>> {
    LAST_FOCUS_HIDE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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
/// 位置要在 `show` **之前**摆好：先显示再挪会让用户看见它从上一次的位置跳过去。
/// 托盘事件还没发生过（插件里没记下托盘位置）时 `move_window_constrained` 会报错，
/// 那时按系统给的默认位置显示，不因为摆不准就不显示。
pub fn show_popover(app: &AppHandle) {
    let Some(window) = app.get_webview_window(POPOVER) else {
        return;
    };
    // 这是一次明确的「打开」，之前那条失焦隐藏的记录到此作废：
    // 留着它只会让紧随其后的一次托盘点击被当成双触发吞掉。
    *last_focus_hide() = None;
    let _ = window.move_window_constrained(platform::tray_position());
    let _ = window.show();
    let _ = window.set_focus();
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
