//! core [`Clock`] 端口在真实进程里的实现：直接读墙钟。
//!
//! **这里曾经复用 core 的 `TokioClock`**——「启动时取一次墙钟当基准，之后加上
//! `tokio::time::Instant` 的增量」。那个类型是为测试的虚拟时间设计的，拿来当生产
//! 时钟有两条实打实的毛病：派生出来的墙钟**不跟随系统的时间校正**（NTP 把系统
//! 时间拨过之后它还停在自己那条线上），以及进程跑得越久、基准与真实墙钟的偏差
//! 越没有上界。而「现在」会经 `report.generatedAt` 出境给客户端，也会决定存档的
//! 保留期裁剪、回合过期判定与读取节奏——错的「现在」会渗进所有这些地方。
//! 所以生产这一侧只读墙钟，`TokioClock` 退回 `quotanest_core::testing`。

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};

// 让装配方 `use crate::platform::Clock` 就够了，不必再从 core 单独引一次。
pub use quotanest_core::ports::Clock;

/// 生产时钟：`now()` 读系统墙钟，`sleep()` 走 tokio 的定时器。
///
/// **`now()` 是整个生产代码里唯一取当前系统时间的地方。** core 那边（领域层、
/// 端口层、应用层）一律禁止读墙钟，验收命令会查；server 与 cli 这边则靠这个类型
/// 收口，配方与 adapter 的观测时间都从注入进去的 `Arc<dyn Clock>` 拿。
///
/// `sleep()` 仍用 `tokio::time::sleep` 而不是自己盯着墙钟：等待要能被
/// `select!` 取消（future 一丢定时器就没了），这是运行时给的能力。
/// 于是它的「现在」与「等多久」来自两个不同的时钟源——**这是有意的**：
/// 前者要跟随系统的时间校正，后者要单调、不被校正拨乱。
pub struct SystemClock;

#[async_trait]
impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }

    async fn sleep(&self, d: TimeDelta) {
        // 负时长（该做的事早就到点了）当成立刻返回。
        tokio::time::sleep(d.to_std().unwrap_or(Duration::ZERO)).await;
    }
}

/// 建一个生产时钟。
pub fn system_clock() -> SystemClock {
    SystemClock
}
