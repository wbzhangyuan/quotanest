//! 主客户端：core 那些端口的真实实现，以及把它们装配成一个 `Runtime` 的接线。
//!
//! 判定全在 core 里做一次，这一层只做两件事：把宿主机的事实翻译成 core 认识的形状
//! （平台、配方、adapter），以及把结果送出去（存储、出口）。
//!
//! 分层与第 2、3 步不同：**这一层就是干 IO 的**，`std::fs` / `std::net` / `std::process` 都在这里。
//! 它上面的 core 一行 IO 都没有，验收命令见 `AGENTS.md`。

// 配置文件：token、serverId、账号 HMAC 密钥；缺键补齐回写，不认识的键原样保留。
pub mod config;
// 三平台的路径、文件系统、目录监听、子进程与系统时钟，实现 core 的 Platform 与 Clock 端口。
pub mod platform;
// adapter 共用的取数零件：可执行文件定位、引擎会话、额度读取、增量读日志。
pub mod recipes;
// 各家 Agent 的 adapter：只做「翻译」不做「判断」。
pub mod agents;
// 报告与事件的去处，实现 core 的 Outlet 端口。
pub mod outlets;
// 持久化，实现 core 的 Store 端口。
pub mod store;
// 只读已入账事件的来源日志，提取会话请求耗时，不改账本。
pub mod usage_speed;
// 把以上装配成一个 core 的 Runtime。
pub mod wiring;

pub use self::config::*;
pub use self::store::*;
pub use self::wiring::*;
