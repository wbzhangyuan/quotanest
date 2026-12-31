//! 事件去重：把回合状态机的快照，翻译成「值得通知用户」的 [`HudEvent`]。
//!
//! 只在 `TurnCompleted` 证据真正让一个回合进入 [`TurnState::Completed`] 时产出
//! 一次 `turnCompleted` 事件，用 [`announced_key`] 去重，保证同一个回合无论被快照
//! 多少次、被 fork 抄进几个会话都只通知一次。规则见
//! docs/05-server-architecture.md 的「事件去重」段。

use std::collections::HashSet;

use chrono::{DateTime, Utc};
use quotanest_protocol::{HudEvent, HudEventKind, TurnState};

use super::activity::ActivitySnapshot;

/// 一次事件计算的结果：本次要发的事件，以及本次新记入已宣布集合的键。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnEventOutcome {
    /// 本次快照里新出现、且需要真正发给客户端的事件（`suppress` 为 true 时恒为空）。
    pub events: Vec<HudEvent>,

    /// 本次快照里新完成、因此新记入已宣布集合的回合键，无论是否被 `suppress`。
    ///
    /// 键的格式见 [`announced_key`]，调用方应把它们并入自己维护的
    /// 已宣布集合，下次调用时通过 [`turn_events`] 的 `announced` 参数传回来。
    pub newly_announced: HashSet<String>,
}

/// 一个回合在已宣布集合里的键。
///
/// `turnId` 是 UUID 形状（[`is_uuid`]）时键为 `vendor:turnId`，会话 id 不进键：uuid 全局唯一，
/// Claude 的 fork 复制品与原件逐条同 uuid，只是换了会话这个容器。其余 id 只在会话内有意义
/// （Codex 的 `external-import-turn-N`、`rollout-4` 这类跨线程重复的局部 id，adapter 的
/// `t<微秒 epoch>` 兜底），键保留会话 id：`vendor:sessionId:turnId`。
/// 已宣布集合的写入与 `prune_announced` 的 `keep` 都走这一个函数。
pub fn announced_key(turn: &quotanest_protocol::Turn) -> String {
    if is_uuid(&turn.turn_id) {
        format!("{}:{}", turn.vendor, turn.turn_id)
    } else {
        format!("{}:{}:{}", turn.vendor, turn.session_id, turn.turn_id)
    }
}

/// `8-4-4-4-12` 的十六进制分组（不分大小写），即 UUID 的文本形状。
pub fn is_uuid(text: &str) -> bool {
    let mut groups = text.split('-');
    for length in [8, 4, 4, 4, 12] {
        match groups.next() {
            Some(group)
                if group.len() == length && group.bytes().all(|b| b.is_ascii_hexdigit()) => {}
            _ => return false,
        }
    }
    groups.next().is_none()
}

/// 从一次活动快照里挑出新完成的回合，产出对应的 [`HudEvent`]。
///
/// - `snapshot`：回合状态机某一刻的读数。
/// - `announced`：此前已经宣布过的回合键集合（[`announced_key`]）；
///   这些键对应的完成回合会被跳过，不会重复发事件。
/// - `suppress`：为 true 时，本次新完成的回合只记入
///   [`TurnEventOutcome::newly_announced`]，不产出事件——用于服务端刚启动时，把
///   启动前就已经完成的回合直接记为「已宣布」而不重新通知一遍。
/// - `now`：当前时间，本函数本身不用它做判断（去重只看回合状态和证据），
///   保留这个参数只是为了和其它领域函数的签名保持一致，方便调用方统一传参。
///
/// 只有 [`TurnState::Completed`] 会发事件：`Running` / `Ended` 一律不发。`Ended` 里包含了「abandoned」这种视图态——abandoned 是
/// 快照时算出来的展示状态，不是状态机真正记录的状态，跑很久工具的回合会先
/// 被判成 `Ended`，下一条 `ToolActivity` 又能把它拉回 `Running`；如果那之前
/// 已经把它当完成事件发出去，状态回退时也没有办法收回，所以这里只认状态机
/// 自己记录的 `Completed`，也就是只由 `TurnCompleted` 证据触发。
pub fn turn_events(
    snapshot: &ActivitySnapshot,
    announced: &HashSet<String>,
    suppress: bool,
    now: DateTime<Utc>,
) -> TurnEventOutcome {
    let _ = now; // 签名保持一致；本函数不拿它做任何判断。

    let mut events = Vec::new();
    let mut newly_announced = HashSet::new();

    for turn in &snapshot.turns {
        if turn.state != TurnState::Completed {
            continue;
        }

        let key = announced_key(turn);
        if announced.contains(&key) {
            continue; // 已经宣布过，跳过
        }

        // `HashSet::insert` 返回 false 说明同一次快照里已经见过这个键：批内也去重，
        // 免得调用方传进来一个含重复回合的快照时发两条一样的事件。
        if !newly_announced.insert(key) {
            continue;
        }
        if suppress {
            continue; // 服务端启动前就已完成的回合：记键但不发
        }

        // 标题回退到 sessionId：会话可能已经从快照的 sessions 列表里消失
        // （例如被 Store 截断），这时没有更好的名字可用。
        let title = snapshot
            .sessions
            .iter()
            .find(|session| session.id == turn.session_id)
            .map_or_else(|| turn.session_id.clone(), |session| session.title.clone());

        events.push(HudEvent {
            kind: HudEventKind::TurnCompleted,
            vendor: turn.vendor.clone(),
            at: turn.observed_at,
            title,
            body: turn.message.clone(),
            session_id: Some(turn.session_id.clone()),
        });
    }

    TurnEventOutcome {
        events,
        newly_announced,
    }
}

/// 算出下一次调用 `Store::prune_announced` 该保留哪些键。
///
/// 返回快照里*所有*回合（不论状态，不只是已完成的）的键，加上调用方额外
/// 想保留的 `extra_keys`（通常是刚刚由 [`turn_events`] 产出的
/// [`TurnEventOutcome::newly_announced`]，因为它此时可能还不在快照里下一轮的
/// 结果中）。
///
/// 这是一个故意接受的边界：被这里判定为「可以裁剪」的会话，如果因为文件被
/// 重新整个读一遍（而不是增量读取）又出现在某次快照里，它的完成回合会被
/// 当成新回合，重新宣布一次。这比无限增长的已宣布集合更划算，也符合
/// docs/05-server-architecture.md 里「集合定期截断」的要求。
pub fn keep_announced(
    snapshot: &ActivitySnapshot,
    extra_keys: impl IntoIterator<Item = String>,
) -> HashSet<String> {
    let mut keys: HashSet<String> = snapshot.turns.iter().map(announced_key).collect();
    keys.extend(extra_keys);
    keys
}
