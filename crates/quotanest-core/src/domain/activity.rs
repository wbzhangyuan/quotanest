//! 对状态机的一次不可变读取：某个时刻每个会话的样子。
//!
//! 不含 token：报告里的 usage 从 `Store::token_buckets` 取。

use quotanest_protocol::{Session, Turn};

/// 某个时刻的会话与回合快照。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivitySnapshot {
    /// 最近活动的在前；`last_activity_at` 降序，相同时 `id` 升序，是全序，快照才可复现。
    pub sessions: Vec<Session>,

    /// 有回合的会话的最新那个回合，顺序与 [`ActivitySnapshot::sessions`] 一致。
    pub turns: Vec<Turn>,
}

impl ActivitySnapshot {
    /// 两个列表都由 `TurnStateMachine::snapshot` 传入，调用方不应再改动它们。
    pub fn new(sessions: Vec<Session>, turns: Vec<Turn>) -> Self {
        Self { sessions, turns }
    }
}
