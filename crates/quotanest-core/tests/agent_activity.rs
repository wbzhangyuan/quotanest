//! 这一组测的其实是领域层：造一台 [`TurnStateMachine`]、喂证据、取快照，再验
//! [`agent_activity_of`] 从快照推出的活跃档位。不碰 Scheduler，但它归 Scheduler
//! 这张卡——额度线的读取节奏就是靠这条推导挑周期的，改坏了整条额度线都跟着错。
//!
//! `tests/read_cadence.rs` 里已有 5 条直接构造快照的同名函数用例；这一份走的是
//! 「证据 → 状态机 → 快照」的真实路径，重叠不要紧，多覆盖有好处。

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{
    ActivitySnapshot, AgentActivity, Evidence, TurnStateMachine, agent_activity_of,
};
use quotanest_core::testing::fixtures::{t0, turn_evidence};
use quotanest_protocol::TurnState;

/// 造一台状态机并喂进 `evidence`，再在 `now` 读一次快照。
fn snapshot_of(evidence: Vec<Evidence>, now: DateTime<Utc>) -> ActivitySnapshot {
    let mut machine = TurnStateMachine::new("claude");
    machine.ingest_all(evidence);
    machine.snapshot(now)
}

/// 有回合在跑就是 turnRunning。
#[test]
fn running_turn_is_turn_running() {
    let snapshot = snapshot_of(
        turn_evidence("s1", "t1", t0(), false),
        t0() + TimeDelta::seconds(5),
    );
    assert!(snapshot.turns[0].is_running());
    assert_eq!(
        agent_activity_of(Some(&snapshot)),
        AgentActivity::TurnRunning
    );
}

/// 没有回合在跑但会话还活着就是 sessionsIdle。
#[test]
fn finished_turn_with_live_session_is_sessions_idle() {
    let snapshot = snapshot_of(
        turn_evidence("s1", "t1", t0(), true),
        t0() + TimeDelta::seconds(30),
    );
    assert!(!snapshot.turns[0].is_running());
    assert!(snapshot.sessions[0].is_live);
    assert_eq!(
        agent_activity_of(Some(&snapshot)),
        AgentActivity::SessionsIdle
    );
}

/// 回合结束、会话也不再活着就是 quiet。
#[test]
fn finished_turn_with_stale_session_is_quiet() {
    let snapshot = snapshot_of(
        turn_evidence("s1", "t1", t0(), true),
        t0() + TimeDelta::minutes(10),
    );
    assert!(!snapshot.sessions[0].is_live);
    assert_eq!(agent_activity_of(Some(&snapshot)), AgentActivity::Quiet);
}

/// 快照为 null（这个 Agent 没有活动能力）也是 quiet。
#[test]
fn missing_snapshot_is_quiet() {
    assert_eq!(agent_activity_of(None), AgentActivity::Quiet);
}

/// 空快照是 quiet。
#[test]
fn empty_snapshot_is_quiet() {
    let snapshot = ActivitySnapshot::new(Vec::new(), Vec::new());
    assert_eq!(agent_activity_of(Some(&snapshot)), AgentActivity::Quiet);
}

/// 看的是快照里的状态——静默太久被判成 ended 的回合不再算 turnRunning。
#[test]
fn abandoned_turn_is_not_running() {
    // 回合没收到结束证据，但静默超过 abandoned_after，快照把它算成 Ended。
    let snapshot = snapshot_of(
        turn_evidence("s1", "t1", t0(), false),
        t0() + TimeDelta::hours(2),
    );
    assert_eq!(snapshot.turns[0].state, TurnState::Ended);
    assert_eq!(agent_activity_of(Some(&snapshot)), AgentActivity::Quiet);
}

/// 多个会话里只要有一个在跑就是 turnRunning。
#[test]
fn any_running_turn_wins() {
    let mut evidence = turn_evidence("s1", "t1", t0(), true);
    evidence.extend(turn_evidence("s2", "t2", t0(), false));
    let snapshot = snapshot_of(evidence, t0() + TimeDelta::seconds(30));
    assert_eq!(
        agent_activity_of(Some(&snapshot)),
        AgentActivity::TurnRunning
    );
}
