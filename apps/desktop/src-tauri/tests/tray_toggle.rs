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

use quotanest_desktop::windows::{hidden_by_this_click, mark_focus_hide};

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
