//! 现代任务栏用 UI Automation 的真实控件边界寻找空白，不假定图标对齐或 Widgets 宽度。
use windows::Win32::{
    Foundation::HWND,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants},
};

struct Apartment(bool);
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 只能由 LayoutWorker 的专用后台线程调用；每次查询的 COM 对象在本线程释放。
pub fn free_region(key: super::windows_layout::LayoutKey) -> Option<i32> {
    let [left, top, right, bottom] = key.bounds;
    let bounds = windows_sys::Win32::Foundation::RECT {
        left,
        top,
        right,
        bottom,
    };
    let taskbar = key.taskbar as windows_sys::Win32::Foundation::HWND;
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if initialized.is_err() {
        return None;
    }
    let _apartment = Apartment(true);
    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let root = unsafe { automation.ElementFromHandle(HWND(taskbar)) }.ok()?;
    let condition = unsafe { automation.CreateTrueCondition() }.ok()?;
    let elements = unsafe { root.FindAll(TreeScope_Descendants, &condition) }.ok()?;
    let count = unsafe { elements.Length() }.ok()?;
    if !(1..=2048).contains(&count) {
        return None;
    }
    let mut occupied = Vec::new();
    for index in 0..count {
        let element = unsafe { elements.GetElement(index) }.ok()?;
        let kind = unsafe { element.CurrentControlType() }.ok()?;
        // Button、CheckBox、Hyperlink、ListItem、MenuItem、TabItem 都可能用于系统任务栏控件。
        if ![50000, 50002, 50005, 50007, 50011, 50019].contains(&kind.0) {
            continue;
        }
        if unsafe { element.CurrentIsOffscreen() }.ok()?.as_bool() {
            continue;
        }
        let rect = unsafe { element.CurrentBoundingRectangle() }.ok()?;
        if rect.bottom <= bounds.top || rect.top >= bounds.bottom || rect.right <= rect.left {
            continue;
        }
        occupied.push((rect.left.max(bounds.left), rect.right.min(bounds.right)));
    }
    crate::system_monitor::taskbar_gap(
        (bounds.left, bounds.right),
        &occupied,
        key.width,
        key.margin,
    )
}
