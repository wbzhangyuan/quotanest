//! 回合完成事件与去重的用例：只在回合真正进入 `Completed` 时发一次，
//! UUID 形状的 turnId 键是 `vendor:turnId`，其余（会话内局部 id、`t<微秒>` 兜底）是
//! `vendor:sessionId:turnId`。

use std::collections::HashSet;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::domain::{
    ActivitySnapshot, Evidence, EvidenceKind, TurnStateMachine, keep_announced, turn_events,
};
use quotanest_protocol::{HudEventKind, Session, Turn, TurnState};

// ---------------------------------------------------------------- 测试辅助

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, 0)
        .single()
        .expect("固定日期一定有唯一解")
}

fn session_meta(session_id: &str, at: DateTime<Utc>, title: &str) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::SessionMeta {
            title: Some(title.to_string()),
            workspace: None,
            model: None,
            entrypoint: None,
        },
    )
}

fn turn_started(session_id: &str, at: DateTime<Utc>, turn_id: &str) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::TurnStarted {
            turn_id: turn_id.to_string(),
        },
    )
}

fn turn_completed(session_id: &str, at: DateTime<Utc>, message: Option<&str>) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::TurnCompleted {
            message: message.map(str::to_string),
        },
    )
}

fn turn_interrupted(session_id: &str, at: DateTime<Utc>) -> Evidence {
    Evidence::new(session_id, at, EvidenceKind::TurnInterrupted)
}

fn keys(items: &[&str]) -> HashSet<String> {
    items.iter().map(|k| (*k).to_string()).collect()
}

// -------------------------------------------------------------------- 用例

/// 一个完成的回合发一次 turnCompleted 事件
#[test]
fn a_completed_turn_emits_one_event() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        session_meta("s1", at(10, 0), "fix the tests"),
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), Some("Done.")),
    ]);
    let snapshot = machine.snapshot(at(10, 2));

    let outcome = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));

    assert_eq!(outcome.events.len(), 1);
    let event = &outcome.events[0];
    assert_eq!(event.kind, HudEventKind::TurnCompleted);
    assert_eq!(event.vendor, "Claude");
    assert_eq!(event.at, at(10, 1));
    assert_eq!(event.title, "fix the tests");
    assert_eq!(event.body.as_deref(), Some("Done."));
    assert_eq!(event.session_id.as_deref(), Some("s1"));
    assert_eq!(outcome.newly_announced, keys(&["Claude:s1:u1"]));
}

/// 同一个回合第二次调用不再重复发事件
#[test]
fn the_same_turn_is_not_announced_twice() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        session_meta("s1", at(10, 0), "fix the tests"),
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), None),
    ]);
    let snapshot = machine.snapshot(at(10, 2));

    let first = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));
    let second = turn_events(&snapshot, &first.newly_announced, false, at(10, 2));

    assert_eq!(first.events.len(), 1);
    assert!(second.events.is_empty());
    assert!(second.newly_announced.is_empty());
}

/// suppress 为 true 只记键不发事件，供服务端启动前已完成的回合使用
#[test]
fn suppress_records_the_key_without_emitting() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        session_meta("s1", at(10, 0), "fix the tests"),
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), None),
    ]);
    let snapshot = machine.snapshot(at(10, 2));

    let outcome = turn_events(&snapshot, &HashSet::new(), true, at(10, 2));

    assert!(outcome.events.is_empty());
    assert_eq!(outcome.newly_announced, keys(&["Claude:s1:u1"]));

    // 记过键之后，即便关闭 suppress 再算一次也不会补发。
    let after = turn_events(&snapshot, &outcome.newly_announced, false, at(10, 2));
    assert!(after.events.is_empty());
}

/// running / ended 一律不发事件
#[test]
fn running_and_ended_never_emit() {
    let mut running = TurnStateMachine::new("Claude");
    running.ingest_all([turn_started("s1", at(10, 0), "u1")]);
    let running_snapshot = running.snapshot(at(10, 1));
    assert_eq!(running_snapshot.turns[0].state, TurnState::Running);
    assert!(
        turn_events(&running_snapshot, &HashSet::new(), false, at(10, 1))
            .events
            .is_empty()
    );

    let mut ended = TurnStateMachine::new("Claude");
    ended.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_interrupted("s1", at(10, 1)),
    ]);
    let ended_snapshot = ended.snapshot(at(10, 2));
    assert_eq!(ended_snapshot.turns[0].state, TurnState::Ended);
    assert!(
        turn_events(&ended_snapshot, &HashSet::new(), false, at(10, 2))
            .events
            .is_empty()
    );

    // abandoned 也是 ended 视图，同样不发；30 分钟静默之后重新快照。
    let mut abandoned_machine = TurnStateMachine::new("Claude");
    abandoned_machine.ingest_all([turn_started("s1", at(10, 0), "u1")]);
    let abandoned_snapshot = abandoned_machine.snapshot(at(10, 31));
    assert_eq!(abandoned_snapshot.turns[0].state, TurnState::Ended);
    assert!(
        turn_events(&abandoned_snapshot, &HashSet::new(), false, at(10, 31))
            .events
            .is_empty()
    );
}

/// 多个会话各自成键，互不影响
#[test]
fn multiple_sessions_get_their_own_keys() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), None),
        turn_started("s2", at(10, 0), "u2"),
        turn_completed("s2", at(10, 1), None),
    ]);
    let snapshot = machine.snapshot(at(10, 2));

    let outcome = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));

    assert_eq!(outcome.events.len(), 2);
    assert_eq!(
        outcome.newly_announced,
        keys(&["Claude:s1:u1", "Claude:s2:u2"])
    );
}

/// title 找不到更好的名字时回退到 sessionId
#[test]
fn title_falls_back_to_the_session_id() {
    // 从没发过 SessionMeta，会话自己的 title 已经退到 id；turn_events 按会话
    // id 在 snapshot.sessions 里能找到这个会话，取到的就是这个已经退化的
    // title——最终效果与「找不到会话，直接用 sessionId」一致。
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), Some("Done.")),
    ]);
    let snapshot = machine.snapshot(at(10, 2));
    // 没有 SessionMeta，会话自己的 title 已经退化成 id。
    assert_eq!(snapshot.sessions[0].title, "s1");

    let outcome = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));

    assert_eq!(outcome.events[0].title, "s1");
}

/// 回合所属的会话不在快照里时，标题真正回退到 sessionId
///
/// `title_falls_back_to_the_session_id` 那条其实走不到兜底臂：会话总能在
/// `snapshot.sessions` 里找到，只是它自己的 title 已经退化成 id。这里构造一个
/// 「会话已经从快照里消失」的快照（例如被 Store 截断），让兜底臂真的执行一次。
#[test]
fn title_falls_back_when_the_session_is_missing_from_the_snapshot() {
    let snapshot = ActivitySnapshot::new(
        // 快照里只有另一个会话，回合指向的 `gone` 已经不在了。
        vec![Session {
            id: "other".to_string(),
            vendor: "Claude".to_string(),
            title: "another session".to_string(),
            workspace: None,
            model: None,
            started_at: None,
            last_activity_at: at(10, 1),
            is_live: true,
        }],
        vec![Turn {
            session_id: "gone".to_string(),
            turn_id: "u1".to_string(),
            vendor: "Claude".to_string(),
            state: TurnState::Completed,
            started_at: None,
            observed_at: at(10, 1),
            message: Some("Done.".to_string()),
        }],
    );

    let outcome = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));

    assert_eq!(outcome.events.len(), 1);
    // 没有更好的名字可用，只能拿 sessionId 当标题。
    assert_eq!(outcome.events[0].title, "gone");
    assert_eq!(outcome.events[0].session_id.as_deref(), Some("gone"));
    assert_eq!(outcome.newly_announced, keys(&["Claude:gone:u1"]));
}

/// 同一次快照里出现两个同键回合，只发一条事件
#[test]
fn duplicate_turns_in_one_snapshot_emit_once() {
    // 状态机每个会话只保留一个回合，正常走不到这里；这里直接构造快照模拟
    // 调用方传入含重复回合的情况，锁定批内去重。
    let turn = Turn {
        session_id: "s1".to_string(),
        turn_id: "u1".to_string(),
        vendor: "Claude".to_string(),
        state: TurnState::Completed,
        started_at: None,
        observed_at: at(10, 1),
        message: Some("Done.".to_string()),
    };
    let snapshot = ActivitySnapshot::new(
        vec![Session {
            id: "s1".to_string(),
            vendor: "Claude".to_string(),
            title: "dup".to_string(),
            workspace: None,
            model: None,
            started_at: None,
            last_activity_at: at(10, 1),
            is_live: true,
        }],
        vec![turn.clone(), turn],
    );

    let outcome = turn_events(&snapshot, &HashSet::new(), false, at(10, 2));

    assert_eq!(outcome.events.len(), 1);
    assert_eq!(outcome.newly_announced, keys(&["Claude:s1:u1"]));
}

/// keepAnnounced 返回快照里所有回合的键并入 extraKeys 的并集
#[test]
fn keep_announced_returns_every_turn_key_plus_the_extras() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), None),
        // 仍在运行，非 completed 状态也要保留。
        turn_started("s2", at(10, 0), "u2"),
    ]);
    let snapshot = machine.snapshot(at(10, 2));

    let kept = keep_announced(&snapshot, ["Claude:s3:u3".to_string()]);

    assert_eq!(
        kept,
        keys(&["Claude:s1:u1", "Claude:s2:u2", "Claude:s3:u3"])
    );
}

/// fork 复制品与原件共用的记录 uuid。
const FORKED_UUID: &str = "0f5c6a2e-8d1b-4c3a-9e7f-1a2b3c4d5e6f";

/// 探针：fork 把原会话的回合逐条抄进一个新会话，`turn_id`（记录的 uuid）相同、会话 id 不同。
/// 原件通知过一次，复制品带着已宣布集合再来不再通知——会话 id 只是容器，不是回合身份。
#[test]
fn a_forked_copy_of_a_completed_turn_is_not_announced_again() {
    let mut original = TurnStateMachine::new("Claude");
    original.ingest_all([
        turn_started("s1", at(10, 0), FORKED_UUID),
        turn_completed("s1", at(10, 1), None),
    ]);
    let first = turn_events(
        &original.snapshot(at(10, 2)),
        &HashSet::new(),
        false,
        at(10, 2),
    );
    assert_eq!(first.events.len(), 1);

    let mut forked = TurnStateMachine::new("Claude");
    forked.ingest_all([
        turn_started("s1", at(10, 0), FORKED_UUID),
        turn_completed("s1", at(10, 1), None),
        turn_started("s1-fork", at(10, 0), FORKED_UUID),
        turn_completed("s1-fork", at(10, 1), None),
    ]);
    let second = turn_events(
        &forked.snapshot(at(10, 5)),
        &first.newly_announced,
        false,
        at(10, 5),
    );
    assert!(second.events.is_empty(), "复制品不再通知");
    assert!(second.newly_announced.is_empty());
}

/// 没有 uuid 时 adapter 退到 `t<微秒>` 兜底 id：它不是 UUID 形状，时间戳可能跨会话撞上，
/// 键保留会话 id，两个会话各自通知。
#[test]
fn fallback_turn_ids_keep_the_session_in_the_key() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "t123"),
        turn_completed("s1", at(10, 1), None),
        turn_started("s2", at(10, 0), "t123"),
        turn_completed("s2", at(10, 1), None),
    ]);

    let outcome = turn_events(
        &machine.snapshot(at(10, 2)),
        &HashSet::new(),
        false,
        at(10, 2),
    );

    assert_eq!(outcome.events.len(), 2);
    assert_eq!(
        outcome.newly_announced,
        keys(&["Claude:s1:t123", "Claude:s2:t123"])
    );
}

/// 探针：Codex 的 `external-import-turn-N` 这类 id 只在线程内唯一，不是 UUID 形状，
/// 两个会话撞上同一个 id 是两个不同的回合，各自通知一次。
#[test]
fn session_local_turn_ids_keep_the_session_in_the_key() {
    let mut machine = TurnStateMachine::new("Codex");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "external-import-turn-1"),
        turn_completed("s1", at(10, 1), None),
        turn_started("s2", at(10, 0), "external-import-turn-1"),
        turn_completed("s2", at(10, 1), None),
    ]);

    let outcome = turn_events(
        &machine.snapshot(at(10, 2)),
        &HashSet::new(),
        false,
        at(10, 2),
    );

    assert_eq!(outcome.events.len(), 2, "两个会话各自通知");
    assert_eq!(
        outcome.newly_announced,
        keys(&[
            "Codex:s1:external-import-turn-1",
            "Codex:s2:external-import-turn-1"
        ])
    );
}

/// 大写十六进制的 UUID 与小写同样是 UUID 形状：键去掉会话 id，fork 复制品只通知一次。
#[test]
fn an_uppercase_uuid_is_still_uuid_shaped() {
    let upper = FORKED_UUID.to_ascii_uppercase();
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), &upper),
        turn_completed("s1", at(10, 1), None),
        turn_started("s1-fork", at(10, 0), &upper),
        turn_completed("s1-fork", at(10, 1), None),
    ]);

    let outcome = turn_events(
        &machine.snapshot(at(10, 2)),
        &HashSet::new(),
        false,
        at(10, 2),
    );

    assert_eq!(outcome.events.len(), 1);
    assert_eq!(outcome.newly_announced, keys(&[&format!("Claude:{upper}")]));
}
