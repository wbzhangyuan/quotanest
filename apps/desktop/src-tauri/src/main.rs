//! 桌面壳的二进制壳子。逻辑一律在 `lib.rs`，这里只负责别让 Windows 上多弹一个控制台窗口。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    quotanest_desktop::run();
}
