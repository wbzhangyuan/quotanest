//! 时钟端口：应用层读时间与「等一会儿再做事」的唯一入口。
//!
//! 领域层的规则全是纯函数，时间由调用方传入；但应用层的 Scheduler 得自己知道
//! 「现在几点」并且会等上一段时间再做事，这两件事都经这个端口，测试才能用虚拟
//! 时间跑完整条循环，不必真的等上 60 秒。
//!
//! **实现都在 core 外面**：生产实现在 server 的 `platform/clock.rs`（直接读墙钟），
//! 测试替身在 [`crate::testing`]（[`crate::testing::TokioClock`] 跟着运行时时钟走，
//! [`crate::testing::FixedClock`] 纹丝不动）。core 自己一个实现都不提供，
//! 这一层连取当前系统时间的调用都不许出现。
//!
//! 定时器是 `sleep(d)` 而不是「注册一个回调、拿一个句柄回来取消」：回调式定时器
//! 在 Rust 里要么逼出 `Arc<Mutex<..>>` 套回调、要么逼出 unsafe，
//! 而 `select!` 加 `sleep` 是这门语言的正路，取消就是把 future 丢掉。

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};

/// 当前时间与延时等待。
#[async_trait]
pub trait Clock: Send + Sync {
    /// 现在，一律 UTC。整个 core 里唯一的「现在」。
    fn now(&self) -> DateTime<Utc>;

    /// 睡到 `d` 之后。
    ///
    /// 返回的 future 被 drop 即取消——`select!` 的另一条分支先就绪时，
    /// 这条分支的 future 当场被丢掉，定时器随之消失。
    ///
    /// 只提供一次性等待：周期性任务由调用方在一轮跑完之后重新等下一次，这样
    /// 「下一次什么时候」始终是一次显式决定，不会被一个长期存活的周期定时器
    /// 绑死在固定节奏上。
    async fn sleep(&self, d: TimeDelta);
}
