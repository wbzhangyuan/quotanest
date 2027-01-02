//! 托盘弹窗双触发的那条判定。
//!
//! 点托盘图标关弹窗，真实顺序是「弹窗失焦 → 被隐藏 →（几毫秒后）托盘鼠标抬起」。
//! 托盘点击本身在测试里造不出来，但它背后那条判定——「刚刚那次失焦隐藏是不是这次点击
//! 造成的」——是纯时间窗逻辑，可以钉死。见 `src/windows.rs` 的模块文档。
//!
//! 判定读写一个进程级的静态量，所以**整条序列写在一个用例里**：拆成多条会并行跑，
//! 互相踩对方的时间戳。

use std::thread::sleep;
use std::time::Duration;

use quotanest_desktop::windows::{
    PopoverScreenMetrics, TrayRect, hidden_by_this_click, mark_focus_hide,
    popover_max_height_logical, popover_position_physical,
};

#[test]
fn focus_hide_suppresses_exactly_one_reopen() {
    // 一上来什么都没发生过：托盘点击就该正常打开弹窗。
    assert!(
        !hidden_by_this_click(),
        "没有失焦隐藏记录时不该吞掉托盘点击"
    );

    // 点托盘关弹窗：失焦隐藏紧接着托盘抬起，这一下必须被认出来。
    mark_focus_hide();
    assert!(
        hidden_by_this_click(),
        "紧跟在失焦隐藏后面的托盘点击是双触发，必须吞掉"
    );

    // 时间戳用掉即清：紧接着的第二次点击是用户真的想重新打开，不能再吞。
    assert!(
        !hidden_by_this_click(),
        "时间戳没有被用掉，连着两次点击都会被吞"
    );

    // 超过时间窗的失焦隐藏与这次点击无关，照常打开。
    mark_focus_hide();
    sleep(Duration::from_millis(400));
    assert!(
        !hidden_by_this_click(),
        "隔了 400ms 的失焦隐藏不该再算成同一次点击"
    );
}

#[test]
fn macos_secondary_notch_display_reserves_menu_bar_and_bottom_margin() {
    // 复现真实双屏环境：内建视网膜副屏 1710x1068@2x，work_area 未扣除顶部菜单栏。
    let builtin = PopoverScreenMetrics {
        monitor_x: -3420,
        monitor_y: 0,
        monitor_width: 3420,
        monitor_height: 2136,
        work_x: -3420,
        work_y: 0,
        work_width: 3420,
        work_height: 2136,
        scale_factor: 2.0,
    };
    let tray = TrayRect {
        x: -1400.0,
        y: 0.0,
        width: 48.0,
        height: 76.0,
    };

    let max_h = popover_max_height_logical(builtin, Some(tray), true, 44.0);
    // 顶部至少保留 44 + 4 = 48pt，底部保留 20pt，可用高度 1068 - 48 - 20 = 1000pt。
    assert_eq!(max_h, 1000);

    let pos = popover_position_physical(
        builtin,
        tray,
        520.0 * 2.0,
        f64::from(max_h) * 2.0,
        true,
        44.0,
    );
    // 顶边绝不推到菜单栏之上，底边稳稳落在屏幕底边以内。
    assert!(pos.y >= 88, "顶边应位于菜单栏下方，实际 y={}", pos.y);
    assert!(
        pos.y + (max_h as i32 * 2) <= builtin.work_y + builtin.work_height as i32 - 40,
        "底边应留出安全边距，实际 bottom={}",
        pos.y + (max_h as i32 * 2)
    );
    assert!(pos.x >= builtin.work_x + 16);
    assert!(pos.x + 1040 <= builtin.work_x + builtin.work_width as i32 - 16);
}

#[test]
fn macos_primary_display_uses_work_area_and_keeps_tight_top_gap() {
    let external = PopoverScreenMetrics {
        monitor_x: 0,
        monitor_y: 0,
        monitor_width: 4608,
        monitor_height: 2592,
        work_x: 0,
        work_y: 62,
        work_width: 4608,
        work_height: 2530,
        scale_factor: 2.0,
    };
    let tray = TrayRect {
        x: 3800.0,
        y: 0.0,
        width: 44.0,
        height: 62.0,
    };

    let max_h = popover_max_height_logical(external, Some(tray), true, 44.0);
    assert_eq!(max_h, 1241);

    let pos = popover_position_physical(external, tray, 1040.0, 1500.0, true, 44.0);
    // 主屏菜单栏 31pt + 4pt 间隙 = 35pt = 70px，不出现过大空隙。
    assert_eq!(pos.y, 70);
}

#[test]
fn windows_bottom_taskbar_positions_popover_above_tray_within_work_area() {
    let win_screen = PopoverScreenMetrics {
        monitor_x: 0,
        monitor_y: 0,
        monitor_width: 1920,
        monitor_height: 1080,
        work_x: 0,
        work_y: 0,
        work_width: 1920,
        work_height: 1020,
        scale_factor: 1.25,
    };
    let tray = TrayRect {
        x: 1700.0,
        y: 1020.0,
        width: 32.0,
        height: 60.0,
    };

    let max_h = popover_max_height_logical(win_screen, Some(tray), false, 0.0);
    assert_eq!(max_h, 788);

    let win_h_px = f64::from(max_h) * 1.25;
    let pos = popover_position_physical(win_screen, tray, 520.0 * 1.25, win_h_px, false, 0.0);
    assert!(pos.y >= 10);
    assert!(pos.y as f64 + win_h_px <= 1020.0);
}
