//! 端口层：core 需要外界提供的全部能力，以及它们的值类型。
//!
//! 端口只声明「要什么」，
//! 真实实现（文件系统、子进程、WebSocket 出口、JSON 存储）都在 server 包里；
//! core 自己只拿 trait 对象用，所以这一层照样不碰文件系统、网络、子进程、
//! 环境变量，也不读墙钟——「现在」只能来自 [`Clock`]。
//!
//! 两条形状约定，五个端口通用：
//!
//! - **所有 trait 都要 dyn 兼容**：应用层把它们存成 `Arc<dyn …>`（Registry 存
//!   adapter 与能力对象，Scheduler 存 Store 与 Clock）。因此异步方法一律走
//!   `#[async_trait]`（脱糖成装箱 future），而不是 RPITIT 的 `-> impl Future`。
//! - **所有 trait 都是 `Send + Sync`**，且修改状态的方法取 `&self`：两条线是两个
//!   tokio 任务，句柄要能跨任务共享，写状态由实现自己用内部可变性兜住。

use std::fmt;

pub mod agent_adapter;
pub mod clock;
pub mod outlet;
pub mod platform;
pub mod store;

pub use self::agent_adapter::*;
pub use self::clock::*;
pub use self::outlet::*;
pub use self::platform::*;
pub use self::store::*;

/// 端口调用失败的原因，**只有一个类型名级别的摘要**。
///
/// 错误的原文常常带着本机绝对路径（「文件找不到」「进程起不来」这类底层错误
/// 都会把路径拼进消息），原样转出去就等于把「报告里没有完整路径字段」
/// 这条隐私保证从侧门漏掉。
///
/// 所以压缩发生在**端口边界**，而不是等它一路传到报告里，而且由类型钉死：
/// [`PortError::summary`] 是 `&'static str`，**没法把路径 `format!` 进来**。
/// 要定位细节，靠守护进程本地的
/// 日志，不靠这个值——它会经 `QuotaError::detail` 进 `UsageReport::notices`，
/// 是一条出境通道。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PortError {
    /// 失败摘要，取类型名级别的短词，例如 `"PathNotFound"`、`"ProcessStartFailed"`。
    pub summary: &'static str,
}

impl PortError {
    /// 用一个常量摘要构造。实现方把自己那边的错误分类映射到固定的几个词上。
    pub const fn new(summary: &'static str) -> Self {
        Self { summary }
    }
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PortError({})", self.summary)
    }
}

impl std::error::Error for PortError {}

/// 端口方法的返回类型别名。
pub type PortResult<T> = Result<T, PortError>;
