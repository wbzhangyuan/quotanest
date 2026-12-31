//! 回合状态机的用例。函数名前缀就是分组：
//! `tokens_used_*`（TokensUsed 不进状态机的聚合）、`out_of_order_*`（乱序到达的证据）、
//! `cut_*`（文本按字节设限，在字符边界截断）。

use std::collections::BTreeMap;

use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind, TurnStateMachine};
use quotanest_protocol::{Session, Turn, TurnState};

// ---------------------------------------------------------------- 测试辅助

/// 2026-09-18 当天的某个 UTC 时刻。
fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    at_s(hour, minute, 0)
}

fn at_s(hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, second)
        .single()
        .expect("固定日期一定有唯一解")
}

/// `SessionMeta` 的构造辅助，链式填可选字段。
#[derive(Default)]
struct Meta {
    title: Option<String>,
    workspace: Option<String>,
    model: Option<String>,
}

impl Meta {
    fn new() -> Self {
        Self::default()
    }

    fn title(mut self, title: &str) -> Self {
        self.title = Some(title.to_string());
        self
    }

    fn workspace(mut self, workspace: &str) -> Self {
        self.workspace = Some(workspace.to_string());
        self
    }

    fn model(mut self, model: &str) -> Self {
        self.model = Some(model.to_string());
        self
    }

    fn at(self, session_id: &str, at: DateTime<Utc>) -> Evidence {
        Evidence::new(
            session_id,
            at,
            EvidenceKind::SessionMeta {
                title: self.title,
                workspace: self.workspace,
                model: self.model,
                entrypoint: None,
            },
        )
    }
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

fn tool_activity(
    session_id: &str,
    at: DateTime<Utc>,
    tool: Option<&str>,
    message: Option<&str>,
) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::ToolActivity {
            tool: tool.map(str::to_string),
            message: message.map(str::to_string),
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

/// 造一条 `TokensUsed`：来源与键是账本的唯一键，状态机不看它们，
/// 但证据本身要求必填，所以这里给个默认来源。四个计数同理——状态机从不聚合
/// token，只留 `input` 一个参数以示区别。
fn tokens(session_id: &str, at: DateTime<Utc>, key: &str, input: u64) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::TokensUsed {
            source: "/logs/a.jsonl".to_string(),
            key: key.to_string(),
            model: "claude-opus-5".to_string(),
            input,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        },
    )
}

/// 断言只有一个元素并取出它。
fn single<T>(items: &[T]) -> &T {
    assert_eq!(items.len(), 1, "期望只有一个元素");
    &items[0]
}

fn by_id(sessions: &[Session]) -> BTreeMap<&str, &Session> {
    sessions.iter().map(|s| (s.id.as_str(), s)).collect()
}

// ------------------------------------------------------------ 基本生命周期

/// prompt 开回合，工具活动让它保持运行，完成时带上最后一句回复
#[test]
fn prompt_opens_turn_tool_keeps_running_completion_carries_last_message() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .title("fix the tests")
            .workspace("repo")
            .at("s1", at(10, 0)),
        turn_started("s1", at(10, 0), "u1"),
    ]);
    let mut snapshot = machine.snapshot(at(10, 5));
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert_eq!(single(&snapshot.turns).turn_id, "u1");
    assert_eq!(single(&snapshot.sessions).title, "fix the tests");
    assert_eq!(
        single(&snapshot.sessions).workspace.as_deref(),
        Some("repo")
    );
    // 回合还在跑，无论它开始于多久以前都算活的。
    assert!(single(&snapshot.sessions).is_live);

    machine.ingest_all([
        tool_activity("s1", at(10, 1), Some("Read"), Some("Looking")),
        tokens("s1", at(10, 1), "m:1", 10),
    ]);
    snapshot = machine.snapshot(at(10, 5));
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert_eq!(single(&snapshot.turns).message.as_deref(), Some("Looking"));

    machine.ingest_all([
        tokens("s1", at(10, 2), "m:2", 1),
        turn_completed("s1", at(10, 2), Some("Done.")),
    ]);
    snapshot = machine.snapshot(at(10, 5));
    assert_eq!(single(&snapshot.turns).state, TurnState::Completed);
    assert_eq!(single(&snapshot.turns).message.as_deref(), Some("Done."));
    assert_eq!(single(&snapshot.turns).vendor, "Claude");
}

/// 完成时不带消息就保留此前看到的最后一句
#[test]
fn completion_without_message_keeps_the_last_seen_one() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("Half an answer")),
        turn_completed("s1", at(10, 2), None),
    ]);
    let snapshot = machine.snapshot(at(10, 3));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Completed);
    assert_eq!(turn.message.as_deref(), Some("Half an answer"));
    assert_eq!(turn.observed_at, at(10, 2));
}

/// 工具活动不带消息就保留此前看到的最后一句
///
/// `TurnCompleted` 的同一条语义有 `completion_without_message_keeps_the_last_seen_one`
/// 护着，`ToolActivity` 这一侧由本条守：把 `message: None` 改成也覆盖旧消息，
/// 只有这条会红。
#[test]
fn tool_activity_without_message_keeps_the_last_seen_one() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("Half an answer")),
        tool_activity("s1", at(10, 2), Some("Bash"), None),
    ]);

    let snapshot = machine.snapshot(at(10, 3));
    let turn = single(&snapshot.turns);
    // 没带文本的工具活动不是「答案变成空的」。
    assert_eq!(turn.message.as_deref(), Some("Half an answer"));
    // 但它确实是一次新观测。
    assert_eq!(turn.observed_at, at(10, 2));
    assert_eq!(turn.state, TurnState::Running);
}

/// 不带模型的会话信息保留此前的模型
///
/// 用例里最后一条 `SessionMeta` 若总是带 model，「`None` 表示保留原值」就测不到。
/// 本条专门让最后一条不带 model：改成 `None` 也覆盖旧值，只有这条会红。
#[test]
fn session_meta_without_model_keeps_the_previous_one() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new().title("ask").model("alpha").at("s1", at(10, 0)),
        // 不带 model，只带工作区。
        Meta::new().workspace("repo").at("s1", at(10, 1)),
    ]);

    let snapshot = machine.snapshot(at(10, 2));
    let session = single(&snapshot.sessions);
    assert_eq!(session.model.as_deref(), Some("alpha"));
    assert_eq!(session.workspace.as_deref(), Some("repo"));
    assert_eq!(session.title, "ask");
}

/// abandoned 是快照时算出来的视图，不是状态机记录的状态
///
/// 跑很久工具的回合会先被报成 ended，下一条 `ToolActivity` 又能把它拉回 running——
/// 正因为会回退，`turn_events` 才只认状态机记录的 `Completed`。
/// 这里给的是一条端到端的直接证据。
#[test]
fn abandoned_is_a_view_a_later_tool_activity_brings_the_turn_back() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest(turn_started("s1", at(10, 0), "u1"));

    // 静默超过放弃时限：快照报 ended，但不发明结束时间。
    let abandoned = machine.snapshot(at(10, 31));
    assert_eq!(single(&abandoned.turns).state, TurnState::Ended);
    assert_eq!(single(&abandoned.turns).observed_at, at(10, 0));
    assert!(!single(&abandoned.sessions).is_live);

    // 那个跑了半小时的工具终于写下一条记录：回合被拉回 running。
    machine.ingest(tool_activity(
        "s1",
        at(10, 32),
        Some("Bash"),
        Some("still here"),
    ));
    let back = machine.snapshot(at(10, 33));
    let turn = single(&back.turns);
    assert_eq!(turn.state, TurnState::Running);
    // 还是同一个回合，没有被重开。
    assert_eq!(turn.turn_id, "u1");
    assert_eq!(turn.started_at, Some(at(10, 0)));
    assert_eq!(turn.observed_at, at(10, 32));
    assert_eq!(turn.message.as_deref(), Some("still here"));
    assert!(single(&back.sessions).is_live);
}

/// 被打断的回合已结束，之后的工具活动救不活它
#[test]
fn interrupted_turn_is_over_later_tool_activity_cannot_revive_it() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest(turn_started("s1", at(10, 0), "u1"));
    machine.ingest(tool_activity("s1", at_s(10, 0, 10), None, Some("working")));
    machine.ingest(turn_interrupted("s1", at_s(10, 0, 20)));
    machine.ingest(tool_activity("s1", at(10, 1), None, Some("late noise")));

    let snapshot = machine.snapshot(at(10, 2));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Ended);
    // 中断是最后一次真实观测。
    assert_eq!(turn.observed_at, at_s(10, 0, 20));
    assert_eq!(turn.message.as_deref(), Some("working"));
    // 迟来的记录仍然证明会话活着。
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 1));
}

/// sidechain 证据只刷新已知会话，从不引入新会话
#[test]
fn sidechain_evidence_only_touches_known_sessions() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        Meta::new()
            .title("sub agent prompt")
            .at("s1", at(10, 1))
            .with_sidechain(true),
        turn_started("s1", at(10, 1), "sub").with_sidechain(true),
        tokens("s1", at(10, 1), "m:sub", 999).with_sidechain(true),
        turn_completed("s1", at(10, 1), Some("sub done")).with_sidechain(true),
        Meta::new()
            .title("sub agent only")
            .at("s2", at(10, 1))
            .with_sidechain(true),
        turn_started("s2", at(10, 1), "sub2").with_sidechain(true),
    ]);

    let snapshot = machine.snapshot(at(10, 2));
    // 子 agent 不是用户自己的一次对话。
    let ids: Vec<&str> = snapshot.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["s1"]);
    assert_eq!(single(&snapshot.turns).turn_id, "u1");
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert_eq!(single(&snapshot.turns).message, None);
    // 从没设过标题，就用 id 命名会话。
    assert_eq!(single(&snapshot.sessions).title, "s1");
    // 子 agent 仍然证明 s1 活着。
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 1));
}

// ------------------------------------------ group：TokensUsed 不进状态机的聚合

/// 属于已知会话时只刷新活动时间，不建回合
#[test]
fn tokens_used_known_session_only_touches_activity() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new().title("ask").at("s1", at(10, 0)),
        tokens("s1", at(10, 5), "m:1", 10),
    ]);

    let snapshot = machine.snapshot(at(10, 6));
    // 只有 prompt 能开回合。
    assert!(snapshot.turns.is_empty());
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 5));
    assert!(single(&snapshot.sessions).is_live);
}

/// 对开放的回合不算一次观测：不改状态、不改观测时间
#[test]
fn tokens_used_is_not_an_observation_of_an_open_turn() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tokens("s1", at(10, 40), "m:1", 10),
    ]);

    let snapshot = machine.snapshot(at(10, 41));
    // 花 token 不等于被看见，回合照样算放弃。
    assert_eq!(single(&snapshot.turns).state, TurnState::Ended);
    assert_eq!(single(&snapshot.turns).observed_at, at(10, 0));
    // 但它确实证明了会话还活着。
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 40));
}

/// 未知会话的 TokensUsed 整条丢弃，不产生幽灵会话
#[test]
fn tokens_used_unknown_session_is_dropped_entirely() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest(tokens("never-seen", at(10, 1), "m:1", 7));

    let snapshot = machine.snapshot(at(10, 2));
    // 那次消费由 Store 的账本按模型记账，不需要会话。
    assert!(snapshot.sessions.is_empty());
    assert!(snapshot.turns.is_empty());
}

/// sidechain 与否不影响这一条
#[test]
fn tokens_used_sidechain_makes_no_difference() {
    let mut known = TurnStateMachine::new("Claude");
    known.ingest_all([
        Meta::new().title("ask").at("s1", at(10, 0)),
        tokens("s1", at(10, 5), "m:1", 999).with_sidechain(true),
    ]);
    let known_snapshot = known.snapshot(at(10, 6));
    // 子 agent 的 token 一样证明会话活着。
    assert_eq!(single(&known_snapshot.sessions).last_activity_at, at(10, 5));
    assert!(known_snapshot.turns.is_empty());

    let mut unknown = TurnStateMachine::new("Claude");
    unknown.ingest(tokens("never-seen", at(10, 5), "m:1", 999).with_sidechain(true));
    assert!(unknown.snapshot(at(10, 6)).sessions.is_empty());
}

// ------------------------------------------------------------ 状态之间的迁移

/// 新的 prompt 取代没答完的回合
#[test]
fn a_new_prompt_replaces_an_unfinished_turn() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("partial")),
        turn_started("s1", at(10, 2), "u2"),
    ]);
    let snapshot = machine.snapshot(at(10, 3));
    // 一个会话只报它最新的那个回合。
    assert_eq!(snapshot.turns.len(), 1);
    let turn = single(&snapshot.turns);
    assert_eq!(turn.turn_id, "u2");
    assert_eq!(turn.state, TurnState::Running);
    assert_eq!(turn.message, None);
    assert_eq!(turn.started_at, Some(at(10, 2)));
    assert_eq!(turn.observed_at, at(10, 2));
}

/// 安静超过放弃时限的回合报 ended，且不发明结束时间
#[test]
fn a_silent_turn_past_the_deadline_is_reported_ended() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest(turn_started("s1", at(10, 0), "u1"));

    let snapshot = machine.snapshot(at(10, 29));
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert!(single(&snapshot.sessions).is_live);

    // 要超过时限，光是到点不算。
    let snapshot = machine.snapshot(at(10, 30));
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);

    let snapshot = machine.snapshot(at(10, 31));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Ended);
    // 结束时间保持未知，只留最后一次观测。
    assert_eq!(turn.observed_at, at(10, 0));
    assert_eq!(turn.started_at, Some(at(10, 0)));
    assert!(!single(&snapshot.sessions).is_live);
}

/// 没有开放回合时，生命周期证据只刷新会话
#[test]
fn without_an_open_turn_lifecycle_evidence_only_touches_the_session() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        tool_activity("s1", at(10, 0), None, Some("orphan")),
        turn_completed("s1", at(10, 2), Some("orphan answer")),
        turn_interrupted("s1", at(10, 3)),
    ]);
    let snapshot = machine.snapshot(at(10, 4));
    // 只有 prompt 能开回合。
    assert!(snapshot.turns.is_empty());
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 3));
    assert!(single(&snapshot.sessions).is_live);
}

// ------------------------------------------------- group：乱序到达的证据

/// 过期的工具活动拖不动开放的回合
#[test]
fn out_of_order_stale_tool_activity_cannot_drag_an_open_turn() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(11, 0), Some("Bash"), Some("working")),
        // 从另一个来源合并进来，晚了一个小时。
        tool_activity("s1", at(10, 1), Some("Read"), Some("looking")),
    ]);

    let snapshot = machine.snapshot(at(11, 5));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Running);
    // 旧记录不是一次新观测。
    assert_eq!(turn.observed_at, at(11, 0));
    // 旧记录换不掉更新的消息。
    assert_eq!(turn.message.as_deref(), Some("working"));
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(11, 0));
}

/// 比开放回合还早的 prompt 不许重开它
#[test]
fn out_of_order_a_prompt_older_than_the_open_turn_cannot_reopen_it() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 5), None, Some("working")),
        turn_started("s1", at(10, 2), "u0"),
    ]);

    let snapshot = machine.snapshot(at(10, 6));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.turn_id, "u1");
    assert_eq!(turn.state, TurnState::Running);
    assert_eq!(turn.observed_at, at(10, 5));
    assert_eq!(turn.message.as_deref(), Some("working"));
}

/// 过期的完成照样关掉回合并留下回复
#[test]
fn out_of_order_a_stale_completion_still_closes_the_turn() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 5), None, Some("work")),
        // 终态证据的时间戳落后于其后的活动记录。
        turn_completed("s1", at(10, 3), Some("done")),
    ]);

    let snapshot = machine.snapshot(at(10, 40));
    let turn = single(&snapshot.turns);
    // 已经结束的回合不算被放弃。
    assert_eq!(turn.state, TurnState::Completed);
    // 最后一句回复就是消息。
    assert_eq!(turn.message.as_deref(), Some("done"));
    // 观测时间从不后退。
    assert_eq!(turn.observed_at, at(10, 5));
}

/// 上一个回合迟到的完成关不掉下一个回合
#[test]
fn out_of_order_a_late_completion_of_the_previous_turn_cannot_close_the_next() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 2), Some("first answer")),
        turn_started("s1", at(10, 10), "u2"),
        // u1 的结束证据，晚了一轮才到。
        turn_completed("s1", at(10, 2), Some("first answer")),
    ]);

    let snapshot = machine.snapshot(at(10, 11));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.turn_id, "u2");
    // 比 prompt 还早的完成不是它的答案。
    assert_eq!(turn.state, TurnState::Running);
    assert_eq!(turn.message, None);
    assert_eq!(turn.observed_at, at(10, 10));
}

/// 过期的中断照样结束回合
#[test]
fn out_of_order_a_stale_interruption_still_ends_the_turn() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 5), Some("Bash"), None),
        turn_interrupted("s1", at(10, 4)),
    ]);

    let snapshot = machine.snapshot(at(10, 6));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Ended);
    assert_eq!(turn.observed_at, at(10, 5));
    assert_eq!(turn.message, None);
}

/// 回合已关闭时，乱序到达的 prompt 仍能开下一个回合
#[test]
fn out_of_order_a_prompt_can_still_open_a_turn_once_the_previous_one_closed() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 10), Some("done")),
        turn_started("s1", at(10, 5), "u2"),
    ]);

    let snapshot = machine.snapshot(at(10, 11));
    // 丢掉这条 prompt 就永远丢了这个回合。
    assert_eq!(single(&snapshot.turns).turn_id, "u2");
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert_eq!(single(&snapshot.turns).observed_at, at(10, 5));
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(10, 10));
}

/// 恰好落在观测时刻上的证据不算过期，照常生效
///
/// 过期判断用的是严格小于。把两处 `<` 放宽成 `<=`，只有本条会红——
/// 边界就靠它。三个分支各钉一次。
#[test]
fn out_of_order_evidence_exactly_at_the_boundary_still_counts() {
    // 工具活动与观测时间同一瞬间。
    let mut same_tool = TurnStateMachine::new("Claude");
    same_tool.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 0), None, Some("same instant")),
    ]);
    assert_eq!(
        single(&same_tool.snapshot(at(10, 1)).turns)
            .message
            .as_deref(),
        Some("same instant")
    );

    // prompt 与观测时间同一瞬间：照常开新回合。
    let mut same_prompt = TurnStateMachine::new("Claude");
    same_prompt.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_started("s1", at(10, 0), "u2"),
    ]);
    assert_eq!(single(&same_prompt.snapshot(at(10, 1)).turns).turn_id, "u2");

    // 终态与回合开始同一瞬间：属于这个回合，不是上一个。
    let mut same_done = TurnStateMachine::new("Claude");
    same_done.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 0), Some("done")),
    ]);
    let snapshot = same_done.snapshot(at(10, 1));
    let turn = single(&snapshot.turns);
    assert_eq!(turn.state, TurnState::Completed);
    assert_eq!(turn.message.as_deref(), Some("done"));
}

/// 过期的 token 与过期的会话信息都不受这条规则限制
#[test]
fn out_of_order_stale_tokens_and_session_meta_are_exempt() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(11, 0), "u1"),
        tokens("s1", at(10, 1), "m:1", 5),
        Meta::new()
            .title("the first ask")
            .model("alpha")
            .at("s1", at(10, 1)),
    ]);

    let snapshot = machine.snapshot(at(11, 5));
    assert_eq!(single(&snapshot.sessions).title, "the first ask");
    assert_eq!(single(&snapshot.sessions).model.as_deref(), Some("alpha"));
    // 两条都比会话活动时间旧，拉不回去。
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(11, 0));
    // 两条都没碰到回合。
    assert_eq!(single(&snapshot.turns).observed_at, at(11, 0));
}

/// 时间倒着走也按到达顺序处理
#[test]
fn out_of_order_arrival_order_wins_even_if_time_runs_backwards() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .title("arrived first")
            .model("alpha")
            .at("s1", at(10, 30)),
        Meta::new()
            .title("arrived second")
            .model("beta")
            .at("s1", at(10, 20)),
        Meta::new().model("gamma").at("s1", at(10, 10)),
    ]);

    let snapshot = machine.snapshot(at(10, 40));
    let session = single(&snapshot.sessions);
    // 第一个看到的标题胜出，不是最早的那个。
    assert_eq!(session.title, "arrived first");
    // 最后到达的胜出，不管它的时钟说自己有多老。
    assert_eq!(session.model.as_deref(), Some("gamma"));
}

/// 会话从它第一条证据开始，活动时间从不后退
#[test]
fn out_of_order_session_starts_at_its_first_evidence_and_activity_never_rewinds() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 30), "u1"),
        Meta::new().workspace("repo").at("s1", at(9, 0)),
        Meta::new().workspace("repo").at("s1", at(10, 45)),
        Meta::new().workspace("repo").at("s1", at(10, 5)),
    ]);

    let snapshot = machine.snapshot(at(10, 46));
    let session = single(&snapshot.sessions);
    // 第一条被看到的证据，不是最早的那条。
    assert_eq!(session.started_at, Some(at(10, 30)));
    // 后到但时钟更老的记录拉不回它。
    assert_eq!(session.last_activity_at, at(10, 45));
}

// ------------------------------------------------------- 标题、模型、工作区

/// 第一个标题胜出、最新的模型胜出，没有标题的会话退回工作区名
#[test]
fn first_title_wins_latest_model_wins_workspace_names_the_rest() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .title("first ask")
            .model("claude-opus-5")
            .at("s1", at(10, 0)),
        Meta::new()
            .title("second ask")
            .workspace("repo")
            .at("s1", at(10, 1)),
        Meta::new().model("claude-sonnet-5").at("s1", at(10, 2)),
        Meta::new().workspace("other-repo").at("s2", at(10, 3)),
    ]);
    let snapshot = machine.snapshot(at(10, 4));
    let sessions = by_id(&snapshot.sessions);
    assert_eq!(sessions["s1"].title, "first ask");
    assert_eq!(sessions["s1"].model.as_deref(), Some("claude-sonnet-5"));
    // None 表示保留原值。
    assert_eq!(sessions["s1"].workspace.as_deref(), Some("repo"));
    assert_eq!(sessions["s1"].started_at, Some(at(10, 0)));
    assert_eq!(sessions["s2"].title, "other-repo");
}

/// 空串不算标题：先来一条空标题，后面真标题照样填得进去
#[test]
fn an_empty_title_does_not_claim_the_slot() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new().title("").at("s1", at(10, 0)),
        Meta::new().title("the real ask").at("s1", at(10, 1)),
    ]);

    // 空串占了位，会话就永远显示空标题——它也挡住了「没有标题时退回工作区名」。
    assert_eq!(
        single(&machine.snapshot(at(10, 2)).sessions).title,
        "the real ask"
    );
}

// ---------------------------- group：文本按字节设限，在字符边界截断

/// 超出默认上限一个字节的 ascii 消息正好少一个字节
#[test]
fn cut_ascii_message_one_byte_over_the_default_budget() {
    let mut machine = TurnStateMachine::new("Claude");
    let long = "a".repeat(2049);
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some(&long)),
    ]);
    let snapshot = machine.snapshot(at(10, 2));
    let message = single(&snapshot.turns).message.clone().expect("有消息");
    assert_eq!(message, "a".repeat(2048));
    assert_eq!(message.len(), 2048);
}

/// 三字节字符的消息裁到预算内的整字符
#[test]
fn cut_three_byte_characters_land_on_whole_characters() {
    let mut machine = TurnStateMachine::new("Claude");
    let long = "汉".repeat(2048);
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), Some(&long)),
    ]);
    let snapshot = machine.snapshot(at(10, 2));
    let message = single(&snapshot.turns).message.clone().expect("有消息");
    assert!(message.len() <= 2048);
    // 2048 字节装得下 682 个整字符，还余 2 字节。
    assert_eq!(message.len(), 682 * 3);
    // 最后一个字符是完整的，不是三分之二个。
    assert_eq!(message, "汉".repeat(682));
}

/// 四字节字符要么整个留下、要么整个丢掉，绝不切出半个
#[test]
fn cut_a_surrogate_pair_is_kept_whole_or_dropped_whole() {
    let mut tight = TurnStateMachine::new("Claude").with_max_message_bytes(5);
    tight.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("ab😀cd")),
    ]);
    let snapshot = tight.snapshot(at(10, 2));
    let cut = single(&snapshot.turns).message.clone().expect("有消息");
    // 这个 emoji 要 4 字节，只剩 3 字节。
    assert_eq!(cut, "ab");
    assert_eq!(cut.len(), 2);
    // 没有半个字符活下来：还能再原样编码一次。
    assert_eq!(String::from_utf8(cut.clone().into_bytes()).unwrap(), cut);

    let mut exact = TurnStateMachine::new("Claude").with_max_message_bytes(6);
    exact.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("ab😀cd")),
    ]);
    let snapshot = exact.snapshot(at(10, 2));
    let kept = single(&snapshot.turns).message.clone().expect("有消息");
    assert_eq!(kept, "ab😀");
    assert_eq!(kept.len(), 6);
}

/// 正好卡在上限上的消息原样保留
#[test]
fn cut_a_message_exactly_at_the_budget_is_kept_as_is() {
    let mut machine = TurnStateMachine::new("Claude").with_max_message_bytes(8);
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        tool_activity("s1", at(10, 1), None, Some("abcdefgh")),
    ]);
    assert_eq!(
        single(&machine.snapshot(at(10, 2)).turns)
            .message
            .as_deref(),
        Some("abcdefgh")
    );

    machine.ingest(turn_completed("s1", at(10, 2), Some("klmnopqrstu")));
    // 超一个字节就裁一个字节。
    assert_eq!(
        single(&machine.snapshot(at(10, 3)).turns)
            .message
            .as_deref(),
        Some("klmnopqr")
    );
}

/// 标题也在字符边界上裁，按它自己的预算
#[test]
fn cut_titles_use_their_own_budget() {
    let mut tight = TurnStateMachine::new("Claude").with_max_title_bytes(5);
    tight.ingest(Meta::new().title("ab😀cd").at("s1", at(10, 0)));
    // 这个 emoji 要 4 字节，只剩 3 字节。
    assert_eq!(single(&tight.snapshot(at(10, 1)).sessions).title, "ab");

    let mut exact = TurnStateMachine::new("Claude").with_max_title_bytes(6);
    exact.ingest(Meta::new().title("ab😀cd").at("s1", at(10, 0)));
    assert_eq!(single(&exact.snapshot(at(10, 1)).sessions).title, "ab😀");

    let mut by_default = TurnStateMachine::new("Claude");
    by_default.ingest(Meta::new().title(&"汉".repeat(300)).at("s1", at(10, 0)));
    let snapshot = by_default.snapshot(at(10, 1));
    let title = &single(&snapshot.sessions).title;
    // 第一句 prompt 可以长得像篇作文。
    assert!(title.len() <= 256);
    assert_eq!(*title, "汉".repeat(85));
}

/// 工作区只保留路径的最后一段
#[test]
fn workspace_keeps_only_the_last_path_segment() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .workspace("/Users/ann/code/quotanest")
            .at("posix", at(10, 0)),
        Meta::new()
            .workspace(r"C:\Users\ann\code\quotanest")
            .at("windows", at(10, 0)),
        Meta::new()
            .workspace("/Users/ann/code/quotanest/")
            .at("trailing", at(10, 0)),
        Meta::new()
            .workspace(r"C:\Users\ann\code\quotanest\")
            .at("trailing-windows", at(10, 0)),
        Meta::new().workspace("quotanest").at("plain", at(10, 0)),
        Meta::new().workspace("/").at("root", at(10, 0)),
    ]);

    let snapshot = machine.snapshot(at(10, 1));
    let actual: BTreeMap<&str, Option<&str>> = snapshot
        .sessions
        .iter()
        .map(|s| (s.id.as_str(), s.workspace.as_deref()))
        .collect();
    assert_eq!(
        actual,
        BTreeMap::from([
            ("posix", Some("quotanest")),
            ("windows", Some("quotanest")),
            ("trailing", Some("quotanest")),
            ("trailing-windows", Some("quotanest")),
            ("plain", Some("quotanest")),
            ("root", Some("/")),
        ])
    );
}

/// 工作区与标题同一份预算，空的工作区不算工作区
#[test]
fn workspace_shares_the_title_budget_and_empty_is_not_a_workspace() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .workspace(&"汉".repeat(5000))
            .at("long", at(10, 0)),
        Meta::new().workspace("").at("empty", at(10, 0)),
        Meta::new().workspace("  ").at("blank", at(10, 0)),
    ]);
    let mut tight = TurnStateMachine::new("Claude").with_max_title_bytes(1);
    tight.ingest(Meta::new().workspace("/home/中文").at("tight", at(10, 0)));

    let snapshot = machine.snapshot(at(10, 1));
    let sessions = by_id(&snapshot.sessions);
    // 兜底用的标题一样有界。
    assert!(sessions["long"].title.len() <= 256);
    assert_eq!(
        sessions["long"].workspace.as_deref(),
        Some(&*"汉".repeat(85))
    );
    assert_eq!(sessions["empty"].workspace, None);
    // 空工作区落回 id。
    assert_eq!(sessions["empty"].title, "empty");
    // 空白什么也没命名。
    assert_eq!(sessions["blank"].workspace, None);

    let tight_snapshot = tight.snapshot(at(10, 1));
    let cut_to_nothing = single(&tight_snapshot.sessions);
    // 预算连一个字符都装不下就没有工作区。
    assert_eq!(cut_to_nothing.workspace, None);
    assert_eq!(cut_to_nothing.title, "tight");
}

// ---------------------------------------------------------------- 时间与裁剪

/// 工作区的空白裁剪把 BOM 也算作空白
///
/// `char::is_whitespace` 不含 U+FEFF，实现里显式补上了这一个码位，本条钉住它：
/// BOM 在工作区名字里是不可见的脏字符，留着会让同一个目录出现两种写法。
#[test]
fn workspace_trims_the_bom_too() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new()
            .workspace("\u{FEFF}repo\u{FEFF}")
            .at("bom", at(10, 0)),
        Meta::new().workspace("\u{FEFF}").at("only-bom", at(10, 0)),
        Meta::new()
            .workspace("\u{FEFF} /home/ann/repo \u{FEFF}")
            .at("mixed", at(10, 0)),
    ]);

    let snapshot = machine.snapshot(at(10, 1));
    let sessions = by_id(&snapshot.sessions);
    assert_eq!(sessions["bom"].workspace.as_deref(), Some("repo"));
    // 只有一个 BOM 的工作区裁完什么也不剩，不算工作区。
    assert_eq!(sessions["only-bom"].workspace, None);
    assert_eq!(sessions["only-bom"].title, "only-bom");
    // BOM 与普通空白混在一起，裁完再取最后一段。
    assert_eq!(sessions["mixed"].workspace.as_deref(), Some("repo"));
}

/// 状态机报出的每个时间都是 UTC，无论它从哪个时区来。
///
/// `DateTime<Utc>` 从类型上就不可能是本地时间，所以这里验的是入口换算：
/// 带偏移量的同一瞬间，结果与直接给 UTC 完全相同。
#[test]
fn every_reported_time_is_utc_whatever_zone_it_came_from() {
    let mut machine = TurnStateMachine::new("Claude");
    let offset = FixedOffset::east_opt(8 * 3600).expect("东八区");
    let shifted: DateTime<FixedOffset> = at(10, 1).with_timezone(&offset);
    // 这条测试的前提就是一个还不是 UTC 的时间。
    assert_ne!(shifted.offset().local_minus_utc(), 0);

    machine.ingest_all([
        turn_started("s1", shifted.with_timezone(&Utc), "u1"),
        tokens("s1", shifted.with_timezone(&Utc), "m:1", 1),
        tokens("s1", at(10, 2), "m:2", 0),
    ]);

    let snapshot = machine.snapshot(at(10, 3));
    let session = single(&snapshot.sessions);
    assert_eq!(session.last_activity_at, at(10, 2));
    assert_eq!(session.started_at, Some(at(10, 1)));
    assert_eq!(single(&snapshot.turns).observed_at, at(10, 1));
    assert_eq!(single(&snapshot.turns).started_at, Some(at(10, 1)));
}

/// prune 删掉早于历史窗口的会话
#[test]
fn prune_drops_sessions_older_than_the_history_window() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s-old", at(8, 0), "old"),
        tokens("s-old", at(8, 0), "m:old", 5),
        turn_started("s-new", at(10, 0), "new"),
        tokens("s-new", at(10, 0), "m:new", 7),
    ]);
    machine.prune(at(11, 0), TimeDelta::hours(2));

    let snapshot = machine.snapshot(at(11, 0));
    assert_eq!(single(&snapshot.sessions).id, "s-new");
    assert_eq!(single(&snapshot.turns).turn_id, "new");
}

/// prune 保留正好卡在截止点上的，丢掉早一秒的
#[test]
fn prune_keeps_the_cutoff_itself() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        // 截止点是 09:00。
        turn_started("s-edge", at(9, 0), "edge"),
        turn_started("s-gone", at_s(8, 59, 59), "gone"),
    ]);
    machine.prune(at(11, 0), TimeDelta::hours(2));

    let snapshot = machine.snapshot(at(11, 0));
    // 截止点本身还不算过去。
    assert_eq!(single(&snapshot.sessions).id, "s-edge");
    assert_eq!(single(&snapshot.sessions).last_activity_at, at(9, 0));
}

/// 时钟落后于证据时会话仍然算活的
#[test]
fn a_clock_behind_the_evidence_still_counts_as_live() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest(turn_started("s1", at(10, 5), "u1"));

    let snapshot = machine.snapshot(at(10, 0));
    assert_eq!(single(&snapshot.turns).state, TurnState::Running);
    assert_eq!(single(&snapshot.turns).observed_at, at(10, 5));
    assert!(single(&snapshot.sessions).is_live);

    machine.ingest(turn_completed("s1", at(10, 5), Some("done")));
    let snapshot = machine.snapshot(at(10, 0));
    assert_eq!(single(&snapshot.turns).state, TurnState::Completed);
    // 来自未来的证据当作刚刚发生。
    assert!(single(&snapshot.sessions).is_live);
}

/// 会话按最近活动倒序返回，回合与它对齐
#[test]
fn sessions_come_back_newest_first_with_turns_aligned() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s-a", at(10, 0), "a1"),
        Meta::new().title("no turn yet").at("s-c", at(10, 2)),
        turn_started("s-b", at(10, 5), "b1"),
    ]);
    let snapshot = machine.snapshot(at(10, 6));
    let ids: Vec<&str> = snapshot.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["s-b", "s-c", "s-a"]);
    // 没有回合的会话被跳过，顺序不变。
    let turn_ids: Vec<&str> = snapshot
        .turns
        .iter()
        .map(|t| t.session_id.as_str())
        .collect();
    assert_eq!(turn_ids, ["s-b", "s-a"]);
}

/// 活动时间相同的会话按 id 升序排，快照可复现。
///
/// 会话存在 `HashMap` 里，迭代序不确定，全序靠这条次级比较兜住。
/// 多跑几台状态机是为了让随机化的哈希种子有机会翻车。
#[test]
fn sessions_with_the_same_activity_time_are_ordered_by_id() {
    for _ in 0..16 {
        let mut machine = TurnStateMachine::new("Claude");
        machine.ingest_all([
            Meta::new().at("s-delta", at(10, 0)),
            Meta::new().at("s-bravo", at(10, 0)),
            Meta::new().at("s-charlie", at(10, 0)),
            Meta::new().at("s-alpha", at(10, 0)),
        ]);
        let snapshot = machine.snapshot(at(10, 1));
        let ids: Vec<&str> = snapshot.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["s-alpha", "s-bravo", "s-charlie", "s-delta"]);
    }
}

/// 同一时刻的两次快照相等，且互相独立。
///
/// 快照是值，拿到的是自己的那份，改一份影响不到另一份——
/// 「快照不会被调用方改回状态机里」这条保证就体现在这里。
#[test]
fn two_snapshots_at_the_same_instant_are_equal_and_independent() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        Meta::new().title("ask").at("s1", at(10, 0)),
        turn_started("s1", at(10, 0), "u1"),
        tokens("s1", at(10, 0), "m:1", 3),
    ]);
    let mut first = machine.snapshot(at(10, 1));
    let second = machine.snapshot(at(10, 1));
    assert_eq!(first, second);

    first.sessions.clear();
    first.turns.clear();
    assert_eq!(second.sessions.len(), 1);
    assert_eq!(second.turns.len(), 1);
    // 状态机本身没被这次改动影响。
    assert_eq!(machine.snapshot(at(10, 1)), second);
}

/// 快照里的 `Turn` 与 `Session` 就是协议里的那两个类型，字段直接可比。
#[test]
fn snapshot_produces_protocol_types() {
    let mut machine = TurnStateMachine::new("Claude");
    machine.ingest_all([
        turn_started("s1", at(10, 0), "u1"),
        turn_completed("s1", at(10, 1), Some("done")),
    ]);
    let snapshot = machine.snapshot(at(10, 2));
    let expected_turn = Turn {
        session_id: "s1".to_string(),
        turn_id: "u1".to_string(),
        vendor: "Claude".to_string(),
        state: TurnState::Completed,
        started_at: Some(at(10, 0)),
        observed_at: at(10, 1),
        message: Some("done".to_string()),
    };
    assert_eq!(*single(&snapshot.turns), expected_turn);
    let expected_session = Session {
        id: "s1".to_string(),
        vendor: "Claude".to_string(),
        title: "s1".to_string(),
        workspace: None,
        model: None,
        started_at: Some(at(10, 0)),
        last_activity_at: at(10, 1),
        is_live: true,
    };
    assert_eq!(*single(&snapshot.sessions), expected_session);
}
