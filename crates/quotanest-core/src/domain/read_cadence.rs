//! 读取节奏：一个纯函数，决定下一次该在什么时候读某个 Agent 的额度。
//!
//! 只依赖传入的活跃状态、上次读取时间与连续失败次数，不做 IO，也不调 `Utc::now()`
//! ——`now` 一律由调用方传入，所以同样的输入永远得到同样的输出。规则见
//! docs/05-server-architecture.md 的「读取节奏」表：三档活跃周期、失败退避、
//! 以及不受最小间隔约束的强制刷新。

use chrono::{DateTime, TimeDelta, Utc};

use super::activity::ActivitySnapshot;

/// 某个 Agent 当前的活跃状态，决定下一次额度读取的基准周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentActivity {
    /// 有回合正在运行：读取要跟得上进度，周期最短。
    TurnRunning,

    /// 没有回合在跑，但还有存活的会话（例如刚结束、仍在屏幕上）。
    SessionsIdle,

    /// 既没有运行中的回合，也没有存活的会话：完全安静。
    Quiet,
}

/// 纯函数式的读取节奏策略。
///
/// 生产代码以 [`ReadCadence::default`] 为基础，当前账号的显式获取频率经
/// [`ReadCadence::with_fetch_interval`] 覆盖正常周期。所有时间单位均为 [`TimeDelta`]，返回的
/// [`DateTime`] 一律是 UTC（由类型保证）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadCadence {
    /// 有回合运行中时的读取周期。
    pub running: TimeDelta,

    /// 有存活会话但没有回合运行时的读取周期。
    pub idle: TimeDelta,

    /// 完全安静时的读取周期。
    pub quiet: TimeDelta,

    /// 任何情况下两次读取之间的最小间隔；失败重试也占用这个下限。
    pub min_interval: TimeDelta,

    /// 连续失败退避的上限，避免无限拉长。
    pub max_backoff: TimeDelta,
}

impl Default for ReadCadence {
    /// 默认周期表对应 docs/05-server-architecture.md 的读取节奏表：
    /// 运行中 60 秒、空闲 180 秒、安静 300 秒、最小间隔 60 秒、退避封顶 15 分钟。
    fn default() -> Self {
        Self {
            running: TimeDelta::seconds(60),
            idle: TimeDelta::seconds(180),
            quiet: TimeDelta::seconds(300),
            min_interval: TimeDelta::seconds(60),
            max_backoff: TimeDelta::minutes(15),
        }
    }
}

impl ReadCadence {
    /// 当前账号指定固定的正常读取周期，失败退避仍采用原有基数。
    pub fn with_fetch_interval(self, seconds: u32) -> Self {
        let interval = TimeDelta::seconds(i64::from(seconds)).max(self.min_interval);
        Self {
            running: interval,
            idle: interval,
            quiet: interval,
            ..self
        }
    }

    /// 用默认周期表构造节奏策略，等价于 [`ReadCadence::default`]。
    ///
    /// 要覆盖个别字段时用结构体更新语法：
    /// `ReadCadence { running: TimeDelta::seconds(10), ..ReadCadence::new() }`。
    pub fn new() -> Self {
        Self::default()
    }

    /// 算出下一次该读取额度的时间。
    ///
    /// - `activity`：该 Agent 当前的活跃状态，决定基准周期。
    /// - `last_read_at`：上一次成功发起读取的时间；为 `None` 表示从未读过。
    /// - `consecutive_failures`：连续失败次数，≥ 1 时触发退避。
    /// - `now`：当前时间，仅在 `last_read_at` 为 `None` 或 `force` 为真时使用。
    /// - `force`：控制通道要求的强制刷新，不受最小间隔约束，立即返回 `now`。
    ///
    /// 返回值可能早于 `now`（表示已经到期，调用方应立即读取）。
    pub fn next_read_at(
        &self,
        activity: AgentActivity,
        last_read_at: Option<DateTime<Utc>>,
        consecutive_failures: u32,
        now: DateTime<Utc>,
        force: bool,
    ) -> DateTime<Utc> {
        // 从没读过，或控制通道要求强制刷新：立刻读，强制刷新明确不受最小间隔约束。
        let Some(last_read_at) = last_read_at else {
            return now;
        };
        if force {
            return now;
        }

        // 基准周期只看活跃状态；三档互斥，取对应的一档即可。
        let mut interval = match activity {
            AgentActivity::TurnRunning => self.running,
            AgentActivity::SessionsIdle => self.idle,
            AgentActivity::Quiet => self.quiet,
        };

        if consecutive_failures >= 1 {
            // 指数退避：min_interval × 2^n，n=1 时是 120 秒，随后指数增长直到封顶。
            // 用失败次数而不是基准周期做底数，保证退避序列与活跃状态无关，行为可预测。
            //
            // 先比倍数再做乘法：移位量 ≥ 字长时 `1i64 << 100` 在 debug 构建直接
            // panic，所以绝不能先算出倍数再判断。
            // cap 是封顶相对最小间隔的倍数，`2^n > cap` 当且仅当
            // `n ≥ cap 的位宽`，这个比较本身不会溢出；走到乘法分支时 `2^n ≤ cap`，
            // 乘积不超过 max_backoff。移位量与乘法再各夹一手，任何配置都不会 panic。
            let min_us = self.min_interval.num_microseconds().unwrap_or(i64::MAX);
            let max_us = self.max_backoff.num_microseconds().unwrap_or(i64::MAX);
            // min_interval 为零或负时没有有意义的倍数，按封顶算，免得整数除零 panic。
            let cap = if min_us > 0 { max_us / min_us } else { 0 };
            // 非负整数需要多少位，等价于 64 减前导零个数。
            let bit_length = i64::BITS - cap.leading_zeros();
            interval = if consecutive_failures >= bit_length {
                self.max_backoff
            } else {
                let scaled = min_us.saturating_mul(1i64 << consecutive_failures.min(62));
                TimeDelta::microseconds(scaled.min(max_us))
            };
        }

        // 最小间隔是硬下限：即便某档基准周期比它还短，也不能更频繁地读；失败退避
        // 同样不能低于它。
        if interval < self.min_interval {
            interval = self.min_interval;
        }

        last_read_at + interval
    }
}

/// 由一次活动快照推导该 Agent 的活跃状态，供 [`ReadCadence::next_read_at`] 用。
///
/// 活跃不是一个单独存着的字段，而是快照的函数：有 `is_running` 的回合就是
/// [`AgentActivity::TurnRunning`]，否则有 `is_live` 的会话就是
/// [`AgentActivity::SessionsIdle`]，都没有就是 [`AgentActivity::Quiet`]。
/// `snapshot` 为 `None`（这个 Agent 根本没有活动能力）同样是
/// [`AgentActivity::Quiet`]：看不见活动就按最省的节奏读。
///
/// 纯函数：不读时钟、不做 IO。
pub fn agent_activity_of(snapshot: Option<&ActivitySnapshot>) -> AgentActivity {
    let Some(snapshot) = snapshot else {
        return AgentActivity::Quiet;
    };
    if snapshot.turns.iter().any(|turn| turn.is_running()) {
        return AgentActivity::TurnRunning;
    }
    if snapshot.sessions.iter().any(|session| session.is_live) {
        return AgentActivity::SessionsIdle;
    }
    AgentActivity::Quiet
}
