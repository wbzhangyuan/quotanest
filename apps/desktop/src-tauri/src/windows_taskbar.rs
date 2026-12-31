//! Win32 任务栏子窗口。所有窗口与 GDI 资源只在 Tauri 主线程访问。
//! 经典任务栏预留按钮空间，现代任务栏只使用 UI Automation 确认的空白区域。
use super::windows_layout::{LayoutKey, LayoutWorker};
use crate::system_monitor::MenuContent;
use std::{cell::RefCell, ptr};
use tauri::{AppHandle, Emitter, Manager};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Registry::*},
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

thread_local! {
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
    static LAYOUT: RefCell<LayoutWorker> = RefCell::new(LayoutWorker::new(super::windows_accessibility::free_region));
}
struct Host {
    window: HWND,
    taskbar: HWND,
    buttons: HWND,
    reserved: Option<RECT>,
    applied: Option<RECT>,
    app: AppHandle,
    content: MenuContent,
}
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
fn child(parent: HWND, class: &str) -> HWND {
    unsafe { FindWindowExW(parent, ptr::null_mut(), wide(class).as_ptr(), ptr::null()) }
}
fn rect(window: HWND) -> Option<RECT> {
    let mut value = RECT::default();
    (unsafe { GetWindowRect(window, &mut value) } != 0).then_some(value)
}
fn same_size(a: RECT, b: RECT) -> bool {
    (a.right - a.left, a.bottom - a.top) == (b.right - b.left, b.bottom - b.top)
}

impl Host {
    fn destroy(&mut self) {
        unsafe {
            if IsWindow(self.buttons) != 0
                && let (Some(original), Some(applied)) = (self.reserved, self.applied)
            {
                // Explorer 已自行重排时不拿旧矩形覆盖新布局。
                if let Some(current) = rect(self.buttons)
                    && same_size(current, applied)
                {
                    let parent = GetParent(self.buttons);
                    let mut origin = POINT {
                        x: current.left,
                        y: current.top,
                    };
                    ScreenToClient(parent, &mut origin);
                    MoveWindow(
                        self.buttons,
                        origin.x,
                        origin.y,
                        original.right - original.left,
                        original.bottom - original.top,
                        1,
                    );
                }
            }
            if IsWindow(self.window) != 0 {
                DestroyWindow(self.window);
            }
        }
        self.reserved = None;
        self.applied = None;
    }
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_PAINT {
        let mut paint = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(window, &mut paint) };
        if !dc.is_null() {
            HOST.with(|state| {
                if let Ok(host) = state.try_borrow()
                    && let Some(host) = host.as_ref()
                {
                    draw(dc, window, &host.content);
                }
            });
            unsafe {
                EndPaint(window, &paint);
            }
        }
        return 0;
    }
    if message == WM_LBUTTONUP || message == WM_RBUTTONUP {
        let app = HOST.with(|state| {
            state
                .try_borrow()
                .ok()
                .and_then(|host| host.as_ref().map(|h| h.app.clone()))
        });
        if let Some(app) = app {
            if message == WM_LBUTTONUP {
                crate::windows::show_popover(&app);
            } else {
                if let Some(window) = app.get_webview_window(crate::windows::SETTINGS) {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        }
        return 0;
    }
    if message == WM_ERASEBKGND {
        return 1;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn set_error(app: &AppHandle, message: Option<String>) {
    let state = app.state::<crate::preferences::PreferencesState>();
    let mut error = state.bridge_error.lock().unwrap_or_else(|e| e.into_inner());
    if *error != message {
        *error = message;
        drop(error);
        let _ = app.emit("desktop-settings", crate::preferences::snapshot(app));
    }
}

pub fn close(_app: &AppHandle) {
    LAYOUT.with(|worker| worker.borrow_mut().invalidate());
    destroy_host();
}

fn destroy_host() {
    HOST.with(|state| {
        if let Some(mut host) = state.borrow_mut().take() {
            host.destroy();
        }
    });
}

/// 用与绘制相同的字体量取列宽，末列不预留整块固定空间。
struct MenuLayout {
    columns: Vec<(usize, f64)>,
    width: f64,
}

fn font(size: f64, weight: u32, family: &str, scale: f64) -> HFONT {
    unsafe {
        CreateFontW(
            -(size * scale).round() as i32,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            wide(family).as_ptr(),
        )
    }
}

fn text_width(dc: HDC, font: HFONT, value: &str) -> Option<f64> {
    let value = wide(value);
    let mut size = SIZE::default();
    let previous = unsafe { SelectObject(dc, font) };
    let ok =
        unsafe { GetTextExtentPoint32W(dc, value.as_ptr(), value.len() as i32 - 1, &mut size) };
    unsafe {
        SelectObject(dc, previous);
    }
    (ok != 0).then_some(size.cx as f64)
}

const HEADINGS: [&str; 11] = [
    "Codex",
    "Claude",
    "今日 Token",
    "Fable 周",
    "CPU",
    "GPU",
    "RAM",
    "上传",
    "下载",
    "Antigravity",
    "DISK",
];

fn measure_layout(dc: HDC, content: &MenuContent, scale: f64) -> Option<MenuLayout> {
    if dc.is_null() {
        return None;
    }
    let small = font(10.0, FW_NORMAL, "Segoe UI", scale);
    let large = font(16.0, FW_SEMIBOLD, "Consolas", scale);
    let network = font(13.0, FW_NORMAL, "Consolas", scale);
    let fonts = [small, large, network];
    let result = (|| {
        if fonts.iter().any(|font| font.is_null()) {
            return None;
        }
        let indices: Vec<_> = content
            .order
            .iter()
            .copied()
            .filter(|&index| content.mask & (if index == 7 { 384 } else { 1 << index }) != 0)
            .collect();
        let mut columns = Vec::new();
        let mut x = 2.0 * scale;
        for (position, &index) in indices.iter().enumerate() {
            let width = if index == 7 {
                // Consolas 等宽；按上传、下载中较大的字符预算稳定预留宽度。
                let length = content
                    .network_lengths
                    .into_iter()
                    .max()
                    .unwrap_or(3)
                    .clamp(3, 8);
                text_width(
                    dc,
                    network,
                    &format!("{} MB/s", "8".repeat(usize::from(length))),
                )? + 12.0 * scale
            } else {
                text_width(dc, small, HEADINGS[index])?.max(text_width(
                    dc,
                    large,
                    &content.values[index],
                )?)
            };
            columns.push((index, x));
            x += if position == indices.len() - 1 {
                width
            } else {
                width.max(if index < 4 || index == 9 {
                    54.0 * scale
                } else {
                    40.0 * scale
                }) + content.spacing as f64 * scale
            };
        }
        Some(MenuLayout {
            columns,
            width: x + 2.0 * scale,
        })
    })();
    for font in fonts {
        if !font.is_null() {
            unsafe {
                DeleteObject(font);
            }
        }
    }
    result
}

pub fn update(app: &AppHandle, content: MenuContent) {
    if content.mask == 0 {
        close(app);
        set_error(app, None);
        return;
    }
    let taskbar = unsafe { FindWindowW(wide("Shell_TrayWnd").as_ptr(), ptr::null()) };
    if taskbar.is_null() {
        close(app);
        set_error(app, Some("等待 Windows 任务栏就绪，稍后自动重试。".into()));
        return;
    }
    let recreate = HOST.with(|state| {
        state
            .borrow()
            .as_ref()
            .is_none_or(|host| host.taskbar != taskbar || unsafe { IsWindow(host.window) == 0 })
    });
    if recreate {
        destroy_host();
    }
    let Some(task_rect) = rect(taskbar) else {
        return;
    };
    let dpi = unsafe { GetDpiForWindow(taskbar) }.max(96);
    let scale = dpi as f64 / 96.0;
    let height = task_rect.bottom - task_rect.top;
    if height <= 0 || height > task_rect.right - task_rect.left {
        close(app);
        set_error(app, Some("当前任务栏方向暂不支持常驻摘要。".into()));
        return;
    }
    let paint_scale = scale.min(height as f64 / 32.0);
    let dc = unsafe { GetDC(taskbar) };
    let layout = measure_layout(dc, &content, paint_scale);
    if !dc.is_null() {
        unsafe {
            ReleaseDC(taskbar, dc);
        }
    }
    let Some(layout) = layout else {
        close(app);
        set_error(app, Some("任务栏文字宽度获取失败，稍后自动重试。".into()));
        return;
    };
    let width = layout.width.ceil() as i32;
    let mut parent = child(taskbar, "ReBarWindow32");
    if parent.is_null() {
        parent = child(taskbar, "WorkerW");
    }
    let mut buttons = if parent.is_null() {
        ptr::null_mut()
    } else {
        child(parent, "MSTaskSwWClass")
    };
    if buttons.is_null() && !parent.is_null() {
        buttons = child(parent, "MSTaskListWClass");
    }
    let mut original = None;
    let (x, y, h) = if !buttons.is_null() {
        LAYOUT.with(|worker| worker.borrow_mut().invalidate());
        let Some(mut button_rect) = rect(buttons) else {
            return;
        };
        // 自己预留过的宽度先加回，不能每次刷新都继续缩小。
        HOST.with(|state| {
            if let Some(host) = state.borrow().as_ref()
                && host.buttons == buttons
                && let (Some(old), Some(applied)) = (host.reserved, host.applied)
                && same_size(button_rect, applied)
            {
                // 仅位置变化（自动隐藏或换屏）保留当前位置，恢复真正的原宽。
                button_rect.right = button_rect.left + old.right - old.left;
            }
        });
        if button_rect.right - button_rect.left < width + 160 {
            close(app);
            set_error(app, Some("任务栏空间不足，请减少显示内容。".into()));
            return;
        }
        original = Some(button_rect);
        (
            button_rect.right - width,
            button_rect.top,
            button_rect.bottom - button_rect.top,
        )
    } else {
        parent = taskbar;
        let mut process_id = 0;
        unsafe {
            GetWindowThreadProcessId(taskbar, &mut process_id);
        }
        let key = LayoutKey {
            taskbar: taskbar as usize,
            process_id,
            bounds: [
                task_rect.left,
                task_rect.top,
                task_rect.right,
                task_rect.bottom,
            ],
            width,
            margin: (8.0 * scale) as i32,
            dpi,
        };
        let Some(x) = LAYOUT.with(|worker| worker.borrow_mut().poll(key)) else {
            // 在途查询不能被关闭显示区取消，否则每轮都会废弃刚完成的结果。
            destroy_host();
            set_error(
                app,
                Some("任务栏空间不足或无法读取布局，请减少显示内容。布局变化后将自动重试。".into()),
            );
            return;
        };
        (x, task_rect.top, height)
    };
    if recreate {
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        let class = wide("QuotaNestTaskbarMonitor");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
        // 与 Explorer 父窗口采用相同 DPI 上下文，避免跨进程 SetParent 的 DPI 重置。
        let previous =
            unsafe { SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(parent)) };
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.as_ptr(),
                wide("QuotaNest").as_ptr(),
                WS_CHILD,
                0,
                0,
                width,
                h,
                parent,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if !previous.is_null() {
            unsafe {
                SetThreadDpiAwarenessContext(previous);
            }
        }
        if window.is_null() {
            set_error(app, Some("创建 Windows 任务栏显示区失败。".into()));
            return;
        }
        HOST.with(|state| {
            *state.borrow_mut() = Some(Host {
                window,
                taskbar,
                buttons,
                reserved: None,
                applied: None,
                app: app.clone(),
                content: content.clone(),
            })
        });
    }
    HOST.with(|state| {
        let mut state = state.borrow_mut();
        let Some(host) = state.as_mut() else {
            return;
        };
        host.content = content;
        // 父容器发生替换时从下一轮重新创建，避免留下悬空窗口。
        if unsafe { GetParent(host.window) } != parent {
            host.destroy();
            return;
        }
        if let Some(original) = original {
            let mut origin = POINT {
                x: original.left,
                y: original.top,
            };
            unsafe {
                ScreenToClient(parent, &mut origin);
                MoveWindow(
                    buttons,
                    origin.x,
                    origin.y,
                    original.right - original.left - width,
                    original.bottom - original.top,
                    1,
                );
            }
            host.reserved = Some(original);
            host.applied = rect(buttons);
        }
        let mut origin = POINT { x, y };
        unsafe {
            ScreenToClient(parent, &mut origin);
            SetWindowPos(
                host.window,
                HWND_TOP,
                origin.x,
                origin.y,
                width,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            InvalidateRect(host.window, ptr::null(), 0);
        }
    });
    set_error(app, None);
}

fn light_theme() -> bool {
    let mut value = 0_u32;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").as_ptr(),
            wide("SystemUsesLightTheme").as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    status == 0 && value != 0
}
fn draw(dc: HDC, window: HWND, content: &MenuContent) {
    let mut rect = RECT::default();
    unsafe {
        GetClientRect(window, &mut rect);
    }
    let dpi = unsafe { GetDpiForWindow(window) }.max(96) as f64 / 96.0;
    let scale = dpi.min((rect.bottom - rect.top) as f64 / 32.0);
    let top = ((rect.bottom - rect.top) as f64 - 30.0 * scale) / 2.0;
    let light = light_theme();
    let background = if light { 0x00f3f3f3 } else { 0x00202020 };
    let foreground = if light { 0x001c1c1c } else { 0x00ffffff };
    unsafe {
        let brush = CreateSolidBrush(background);
        FillRect(dc, &rect, brush);
        DeleteObject(brush);
        SetBkMode(dc, TRANSPARENT as i32);
    }
    let Some(layout) = measure_layout(dc, content, scale) else {
        return;
    };
    let small = font(10.0, FW_NORMAL, "Segoe UI", scale);
    let large = font(16.0, FW_SEMIBOLD, "Consolas", scale);
    let network = font(13.0, FW_NORMAL, "Consolas", scale);
    let old = unsafe { SelectObject(dc, small) };
    for &(index, x) in &layout.columns {
        if index == 7 {
            continue;
        }
        unsafe {
            SelectObject(dc, small);
            SetTextColor(dc, foreground);
        }
        let label = wide(HEADINGS[index]);
        unsafe {
            TextOutW(
                dc,
                x.round() as i32,
                top.round() as i32,
                label.as_ptr(),
                label.len() as i32 - 1,
            );
            SelectObject(dc, large);
        }
        let level = match index {
            9 => (content.levels >> 8) & 3,
            0..=3 => (content.levels >> (index * 2)) & 3,
            _ => 0,
        };
        unsafe {
            SetTextColor(
                dc,
                if level == 1 {
                    0x000099ff
                } else if level == 2 {
                    0x004444ff
                } else {
                    foreground
                },
            );
        }
        let value = wide(&content.values[index]);
        unsafe {
            TextOutW(
                dc,
                x.round() as i32,
                (top + 11.0 * scale).round() as i32,
                value.as_ptr(),
                value.len() as i32 - 1,
            );
        }
    }
    unsafe {
        SelectObject(dc, network);
        SetTextColor(dc, foreground);
    }
    let x = layout
        .columns
        .iter()
        .find(|(index, _)| *index == 7)
        .map_or(0.0, |(_, x)| *x);
    for index in 7..9 {
        if content.mask & (1 << index) == 0 {
            continue;
        }
        let y = top + if index == 7 { 0.0 } else { 15.0 * scale };
        let brush = unsafe { CreateSolidBrush(if index == 7 { 0x004c4cff } else { 0x00ff9919 }) };
        let previous_brush = unsafe { SelectObject(dc, brush) };
        let previous_pen = unsafe { SelectObject(dc, GetStockObject(NULL_PEN)) };
        unsafe {
            Ellipse(
                dc,
                x.round() as i32,
                (y + 5.0 * scale).round() as i32,
                (x + 6.0 * scale).round() as i32,
                (y + 11.0 * scale).round() as i32,
            );
            SelectObject(dc, previous_brush);
            SelectObject(dc, previous_pen);
            DeleteObject(brush);
        }
        let value = wide(&content.values[index]);
        unsafe {
            TextOutW(
                dc,
                (x + 12.0 * scale).round() as i32,
                y.round() as i32,
                value.as_ptr(),
                value.len() as i32 - 1,
            );
        }
    }
    unsafe {
        SelectObject(dc, old);
        DeleteObject(small);
        DeleteObject(large);
        DeleteObject(network);
    }
}
