//! 应用层：把端口拼起来，按节奏跑两条线，再把结果发出去。
//!
//! 三块：
//!
//! - [`registry`]：在本机把每个 adapter 探测一遍，为探测到的那些当场取好三项能力；
//! - [`scheduler`]：活动线与额度线两个任务，各自「锁 → 取句柄 → 放锁 → await IO → 锁 → 提交」；
//! - [`runtime`]：装配与生命周期，启动时先把上次保留的报告发出去。
//!
//! 外加 [`status`]：控制面要的只读快照类型。

// Registry：探测与能力工厂，失败只跳过一个 Agent。
pub mod registry;
// Runtime：装配出口与 Scheduler，管启停。
pub mod runtime;
// Scheduler：两条线的并发结构、去抖与「跑完再来一轮」。
pub mod scheduler;
// Status：控制面的只读快照类型。
pub mod status;

pub use self::registry::*;
pub use self::runtime::*;
pub use self::scheduler::*;
pub use self::status::*;
