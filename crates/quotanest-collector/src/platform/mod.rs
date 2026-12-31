//! 平台层：三平台的差异全收在这里，core 与 adapter 里不出现「当前是不是 Windows」。

// 三平台的 home、应用数据目录、可执行文件搜索路径与扩展名。
pub mod paths;
// 真实文件系统，实现 core 的 PlatformFileSystem。
pub mod file_system;
// 目录监听，把变化喂给 Scheduler 的活动线。
pub mod watcher;
// 子进程：按行读、写入、结束；POSIX 先 SIGTERM 再强杀。
pub mod child_process;
// 系统时钟，实现 core 的 Clock 端口。
pub mod clock;
// 把以上拼成 core 的 Platform 端口，按宿主机挑一套路径。
pub mod host;
pub mod system_monitor;

pub use self::child_process::*;
pub use self::clock::*;
pub use self::file_system::*;
pub use self::host::*;
pub use self::paths::*;
pub use self::watcher::*;
