//! 时钟端口的两个假实现，**只给测试用**。
//!
//! 生产的时钟实现在 server 层（`platform/clock.rs`），它直接读墙钟。这里的两个
//! 都不读墙钟——core 连墙钟的调用都不许出现——它们的「现在」要么来自 tokio 的
//! 运行时时钟，要么就是构造时钉死的那一个时刻。
//!
//! 挑哪个：
//!
//! - 要让「现在」跟着 `sleep` 一起走（整条调度循环的用例），用 [`TokioClock`]；
//! - 要让「现在」在整轮里纹丝不动（断言 `observed_at` 等具体字段的用例），用
//!   [`FixedClock`]。

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};

use crate::ports::Clock;

/// `now()` = 基准时刻 + 从那一刻起的运行时经过时间。**测试专用**。
///
/// 它的「经过时间」来自 `tokio::time::Instant`，也就是运行时时钟：
///
/// - `#[tokio::test(start_paused = true)]` 下虚拟时间只在 `tokio::time::advance()`
///   或**所有任务都空闲**时前进，于是 `now()` 与 `sleep()` 一起走虚拟时间，
///   睡三小时不花真实时间；
/// - 不暂停的运行时里它跟着真实的单调时钟走。
///
/// 「所有任务空闲时自动推进到下一个到期点」这一条让测试里不需要任何
/// 「放行 N 轮事件循环」的魔数：`.await` 一下，循环自己跑到下一个时间点。
///
/// **不要拿它当生产时钟。** 它派生出来的墙钟不跟随系统的时间校正（NTP
/// 把系统时间拨过之后它还停在自己那条线上），而且它的语义本来就是为虚拟时间
/// 设计的。生产要的是真墙钟，见 server 的 `platform::SystemClock`。
pub struct TokioClock {
    /// 基准时刻，`now()` 以它为零点。
    base_utc: DateTime<Utc>,
    /// 基准时刻对应的运行时瞬间。
    base_instant: tokio::time::Instant,
}

impl TokioClock {
    /// 以 `base_utc` 为零点建一个时钟。
    pub fn new(base_utc: DateTime<Utc>) -> Self {
        Self {
            base_utc,
            base_instant: tokio::time::Instant::now(),
        }
    }
}

#[async_trait]
impl Clock for TokioClock {
    fn now(&self) -> DateTime<Utc> {
        let elapsed = tokio::time::Instant::now().duration_since(self.base_instant);
        // 经过时间来自单调时钟，非负且不会大到溢出 TimeDelta。
        self.base_utc + TimeDelta::from_std(elapsed).expect("虚拟经过时间不会溢出")
    }

    async fn sleep(&self, d: TimeDelta) {
        // 负时长（该做的事早就到点了）当成立刻返回。
        tokio::time::sleep(d.to_std().unwrap_or(Duration::ZERO)).await;
    }
}

/// `now()` 恒等于构造时给的那个时刻。
///
/// 用在断言具体时间字段的用例上：额度读数的 `observed_at` 直接取时钟的「现在」，
/// 要逐字断言它就不能让「现在」在一轮读取里漂动。[`TokioClock`] 在
/// `start_paused` 下会被空闲自动推进，在不暂停的运行时里会跟着真实时间走，
/// 两种情况都漂；这个不漂。
///
/// `sleep()` 照常走 `tokio::time::sleep`：**时限与「现在」是两件事**，
/// 让时限继续由运行时时钟驱动，`start_paused` 的用例才不用真的等。
/// 于是它的 `now()` 与 `sleep()` 故意不联动——这是测试替身，不是一致的时间模型。
pub struct FixedClock {
    at: DateTime<Utc>,
}

impl FixedClock {
    /// 把「现在」钉在 `at`。
    pub fn new(at: DateTime<Utc>) -> Self {
        Self { at }
    }
}

#[async_trait]
impl Clock for FixedClock {
    fn now(&self) -> DateTime<Utc> {
        self.at
    }

    async fn sleep(&self, d: TimeDelta) {
        tokio::time::sleep(d.to_std().unwrap_or(Duration::ZERO)).await;
    }
}
