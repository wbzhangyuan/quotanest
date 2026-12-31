//! 回合状态机：唯一被允许判断「agent 现在在干什么」的地方。
//!
//! adapter 只把自家记录翻译成 [`Evidence`]。什么算运行中、已完成、
//! 已放弃，全部规则只写在这里，于是每个 Agent 的表现一致。状态机保存每个会话
//! 最新的那个回合，不保存 token：token 归 Store 的账本。
//!
//! 规则集中在这里：
//!
//! * **按到达顺序处理。** 证据按交进来的顺序应用，从不按 [`Evidence::at`] 排序：
//!   adapter 按 agent 写下的顺序读记录，而记录自己的时钟未必同意。
//! * **一切时间都是 UTC。** [`Evidence::at`] 在入口就是 UTC（类型即 `DateTime<Utc>`，
//!   这一条由类型保证），之后状态机存的、报的每个时间都是 UTC，
//!   无论它是从哪个时区来的。
//! * **会话活动时间只前进。** 迟到的证据永远拉不回 `last_activity_at`；
//!   `started_at` 是这个会话第一条被看到的证据的时间，不是最早的那条。
//! * **prompt 拥有回合。** [`EvidenceKind::TurnStarted`] 开一个回合并取代此前的回合。
//!   只有 prompt 能开回合。
//! * **生命周期证据只对开放的回合有效。** [`EvidenceKind::ToolActivity`]、
//!   [`EvidenceKind::TurnCompleted`]、
//!   [`EvidenceKind::TurnInterrupted`] 对已完成或已结束的回合无效，
//!   但仍然刷新会话活动时间。
//! * **过期证据拖不动开放的回合。** 多个来源合并，记录可能晚于更年轻的记录到达。
//!   回合运行中时，比它最后一次观测更早的 `TurnStarted`、`ToolActivity`
//!   只证明会话活着：不改状态、不改观测时间、不改消息。
//!   回合已关闭时不做这个判断，否则乱序到达的 `TurnStarted` 永远开不了新回合。
//! * **回合结束了就是结束了，不管它的时钟怎么说。** `TurnCompleted` 与
//!   `TurnInterrupted` 即使过期也关掉开放的回合：终态证据的时间戳落后于其后的
//!   活动记录并不罕见，把真结束了的回合报成 abandoned 会丢掉最后一句回复。状态与
//!   消息照用，观测时间不后退。唯一的界线是这个回合自己的开始时间：比它还早的终态
//!   证据属于上一个回合（迟到的上一条结束），只刷新会话活动时间。
//! * **静默不算完成。** 开放的回合超过 [`TurnStateMachine::abandoned_after`] 没有新观测
//!   就报 ended，并保留最后一次真实观测的时间，不发明结束时间。
//! * **子 agent 只证明活着。** 标了 [`Evidence::is_sidechain`] 的证据只刷新已知会话；
//!   会话未知就整条丢弃，既不建会话也不建回合。
//! * **token 不在这里聚合。** [`EvidenceKind::TokensUsed`] 属于已知会话时只刷新会话
//!   活动时间，不建回合、不改状态、也不走过期判断；属于未知会话就整条丢弃。
//!   是不是 sidechain 不影响这一条。真正的累加在 Store 的 token 账本里：账本按厂商与
//!   模型分桶，不按会话分，所以状态机丢掉的那条未知会话的 token，账本照样算。
//! * **文本按字节设限，在字符边界截断。** 消息裁到
//!   [`TurnStateMachine::max_message_bytes`]、标题裁到
//!   [`TurnStateMachine::max_title_bytes`] 个 UTF-8 字节，切口落在字符边界上。
//! * **工作区是一个目录名。** 只保留路径最后一段，绝不保留完整路径。

use std::collections::HashMap;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_protocol::{Session, Turn, TurnState};

use super::activity::ActivitySnapshot;
use super::evidence::{Evidence, EvidenceKind};

/// 运行中的回合安静这么久就算丢了客户端，结束时间保持未知。
const DEFAULT_ABANDONED_AFTER_MINUTES: i64 = 30;
/// 这么近被碰过的会话仍算在屏幕上，哪怕两次回合之间。
const DEFAULT_LIVE_WITHIN_MINUTES: i64 = 2;
/// 消息离开状态机前裁到这么多 UTF-8 字节。
const DEFAULT_MAX_MESSAGE_BYTES: usize = 2048;
/// 会话标题裁到这么多 UTF-8 字节；标题同样是用户文本。
const DEFAULT_MAX_TITLE_BYTES: usize = 256;

/// 把证据序列变成「每个会话的最新回合」的纯状态机。无 IO，时间由调用方传入。
#[derive(Debug, Clone)]
pub struct TurnStateMachine {
    /// 一台状态机对应一个 Agent，它产出的一切都带这个厂商标识。
    vendor: String,
    /// 运行中的回合安静这么久就算丢了客户端，结束时间保持未知。
    abandoned_after: TimeDelta,
    /// 这么近被碰过的会话仍算在屏幕上，哪怕两次回合之间。
    live_within: TimeDelta,
    /// 消息离开状态机前裁到这么多 UTF-8 字节。
    max_message_bytes: usize,
    /// 会话标题裁到这么多 UTF-8 字节；标题同样是用户文本。
    max_title_bytes: usize,
    /// 每个会话最新的样子。迭代序不确定，快照靠显式排序保证可复现。
    sessions: HashMap<String, SessionState>,
}

impl TurnStateMachine {
    /// 一台状态机服务一个 Agent，`vendor` 因此写进它产出的每个对象。
    /// 四个阈值取默认值，两个字节预算可以用 `with_*` 覆盖。
    pub fn new(vendor: impl Into<String>) -> Self {
        Self {
            vendor: vendor.into(),
            abandoned_after: TimeDelta::minutes(DEFAULT_ABANDONED_AFTER_MINUTES),
            live_within: TimeDelta::minutes(DEFAULT_LIVE_WITHIN_MINUTES),
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
            max_title_bytes: DEFAULT_MAX_TITLE_BYTES,
            sessions: HashMap::new(),
        }
    }

    /// 覆盖消息的字节预算。
    #[must_use]
    pub fn with_max_message_bytes(mut self, max_message_bytes: usize) -> Self {
        self.max_message_bytes = max_message_bytes;
        self
    }

    /// 覆盖标题（与工作区名共用）的字节预算。
    #[must_use]
    pub fn with_max_title_bytes(mut self, max_title_bytes: usize) -> Self {
        self.max_title_bytes = max_title_bytes;
        self
    }

    /// 按顺序喂一批证据。
    pub fn ingest_all(&mut self, evidence: impl IntoIterator<Item = Evidence>) {
        for item in evidence {
            self.ingest(item);
        }
    }

    /// 应用一条证据。按到达顺序决定，不按 [`Evidence::at`]：adapter 按 agent 写下的
    /// 顺序读记录，而记录自己的时钟未必同意这个顺序。
    pub fn ingest(&mut self, evidence: Evidence) {
        // 整台机器一个时钟。类型已经保证是 UTC；从这里往后每个时间都是 UTC，
        // 比较与快照都不依赖宿主机的时区。
        let at = evidence.at;

        // token 不在状态机里聚合：账本负责算，状态机只拿它当「这个会话还活着」的
        // 证明。所以它在 sidechain 判断之前就返回——是不是子 agent 不影响这一条；
        // 会话未知就整条丢弃，不建幽灵会话（那次消费由账本按模型记账）。
        if matches!(evidence.kind, EvidenceKind::TokensUsed { .. }) {
            if let Some(session) = self.sessions.get_mut(&evidence.session_id) {
                session.touch(at);
            }
            return;
        }

        // 子 agent、sidechain 与合成错误只证明一个我们已经知道的会话还活着，别的什么
        // 都不证明。它们从不引入会话：单凭它们，用户并没有开过这个对话。
        if evidence.is_sidechain {
            if let Some(session) = self.sessions.get_mut(&evidence.session_id) {
                session.touch(at);
            }
            return;
        }

        // 两个预算先取出来：下面拿的是 `self.sessions` 的可变借用，借用检查器不允许
        // 同时再调 `&self` 的方法，所以裁剪写成关联函数、预算写成局部量（Copy）。
        let max_message_bytes = self.max_message_bytes;
        let max_title_bytes = self.max_title_bytes;

        let session = self
            .sessions
            .entry(evidence.session_id.clone())
            .or_insert_with(|| SessionState::new(evidence.session_id.clone(), at));
        session.touch(at);

        // 迟到的证据：多个来源合并在一起时，一条记录可能晚于更年轻的记录到达。
        // 回合开放时，那些「会让它保持开放」但比最后一次观测更早的证据，只证明会话
        // 活着。终态证据不受此限：结束了就是结束了，而它的时钟常常是落后的那个。
        // 回合已关闭则按原样处理，否则乱序到达的 TurnStarted 会被整条丢掉、
        // 新回合永远开不起来。
        if let Some(turn) = session.open_turn() {
            let keeps_open = matches!(
                evidence.kind,
                EvidenceKind::TurnStarted { .. } | EvidenceKind::ToolActivity { .. }
            );
            if keeps_open && at < turn.observed_at {
                return;
            }
            // 完成不可能早于它所回答的那条 prompt：比回合开始还早的终态，是上一个回合
            // 迟到的结束。
            let is_terminal = matches!(
                evidence.kind,
                EvidenceKind::TurnCompleted { .. } | EvidenceKind::TurnInterrupted
            );
            if is_terminal && at < turn.started_at {
                return;
            }
        }

        match evidence.kind {
            EvidenceKind::SessionMeta {
                title,
                workspace,
                model,
                ..
            } => {
                // 第一个标题才是用户认得出的那个，后面的 prompt 都是追问。
                // 空串什么也没命名，不算标题——与下面的工作区同一口径。
                if session.title.is_none()
                    && let Some(title) = title
                {
                    let title = Self::cut(&title, max_title_bytes);
                    if !title.is_empty() {
                        session.title = Some(title);
                    }
                }
                // 工作区可能被拿来当标题用，所以共用同一份预算；空串什么也没命名，
                // 不算工作区。
                if let Some(workspace) = workspace {
                    let name =
                        Self::cut(&Self::last_segment(Self::trim(&workspace)), max_title_bytes);
                    if !name.is_empty() {
                        session.workspace = Some(name);
                    }
                }
                if model.is_some() {
                    session.model = model;
                }
            }

            EvidenceKind::TurnStarted { turn_id } => {
                // 新的 prompt 永远取代此前的回合。
                session.start_turn(turn_id, at);
            }

            EvidenceKind::ToolActivity { message, .. } => {
                let Some(turn) = session.open_turn_mut() else {
                    return;
                };
                turn.state = TurnState::Running;
                turn.observed_at = at;
                if let Some(message) = message {
                    turn.message = Some(Self::cut(&message, max_message_bytes));
                }
            }

            EvidenceKind::TurnCompleted { message } => {
                let Some(turn) = session.open_turn_mut() else {
                    return;
                };
                turn.state = TurnState::Completed;
                turn.observe(at);
                // 完成时没带文本，说明我们此前看到的最后一段文本就是答案。
                if let Some(message) = message {
                    turn.message = Some(Self::cut(&message, max_message_bytes));
                }
            }

            EvidenceKind::TurnInterrupted => {
                let Some(turn) = session.open_turn_mut() else {
                    return;
                };
                turn.state = TurnState::Ended;
                turn.observe(at);
            }

            // 前面已经处理并返回；这一支只为穷尽枚举。
            EvidenceKind::TokensUsed { .. } => {}
        }
    }

    /// 在 `now` 这个时刻读一次状态机。结果是新建的独立值，状态机本身不动，
    /// 所以同一个 `now` 永远给同一个答案。
    pub fn snapshot(&self, now: DateTime<Utc>) -> ActivitySnapshot {
        let mut states: Vec<&SessionState> = self.sessions.values().collect();
        // 全序，快照才可复现：活动时间降序，相同时 id 升序。
        states.sort_by(|a, b| {
            b.last_activity_at
                .cmp(&a.last_activity_at)
                .then_with(|| a.id.cmp(&b.id))
        });

        let mut sessions = Vec::with_capacity(states.len());
        let mut turns = Vec::new();
        for state in states {
            let turn = self.turn_of(state, now);
            let is_running = turn.as_ref().is_some_and(Turn::is_running);
            if let Some(turn) = turn {
                turns.push(turn);
            }
            sessions.push(Session {
                id: state.id.clone(),
                vendor: self.vendor.clone(),
                // 总得有个东西给会话命名；工作区名比一串原始 id 强。
                title: state
                    .title
                    .clone()
                    .or_else(|| state.workspace.clone())
                    .unwrap_or_else(|| state.id.clone()),
                workspace: state.workspace.clone(),
                model: state.model.clone(),
                started_at: Some(state.started_at),
                last_activity_at: state.last_activity_at,
                is_live: is_running || now - state.last_activity_at < self.live_within,
            });
        }

        ActivitySnapshot::new(sessions, turns)
    }

    /// 忘掉比 `history` 更久远的会话，长跑的服务端才有界。
    /// token 不在这里裁：桶归 Store 的账本，保留期由账本自己管。
    pub fn prune(&mut self, now: DateTime<Utc>, history: TimeDelta) {
        let cutoff = now - history;
        self.sessions
            .retain(|_, state| state.last_activity_at >= cutoff);
    }

    fn turn_of(&self, state: &SessionState, now: DateTime<Utc>) -> Option<Turn> {
        let record = state.turn.as_ref()?;
        // 静默不算完成：被放弃的回合报 ended，但保留最后一次真实观测的时间，
        // 不发明结束时间。
        let abandoned = record.is_open() && now - record.observed_at > self.abandoned_after;
        Some(Turn {
            session_id: state.id.clone(),
            turn_id: record.id.clone(),
            vendor: self.vendor.clone(),
            state: if abandoned {
                TurnState::Ended
            } else {
                record.state
            },
            started_at: Some(record.started_at),
            observed_at: record.observed_at,
            message: record.message.clone(),
        })
    }

    /// 把 `text` 裁到至多 `max_bytes` 个 UTF-8 字节。限额按字节算，因为存储和线上
    /// 传输付的是字节的钱；但切口落在字符边界上，绝不切出半个字符——
    /// 结果永远还能再被编码一次。
    fn cut(text: &str, max_bytes: usize) -> String {
        if max_bytes == 0 {
            return String::new();
        }
        for (offset, ch) in text.char_indices() {
            // `offset` 就是已保留的 UTF-8 字节数，也永远是一个字符边界。
            if offset + ch.len_utf8() > max_bytes {
                return text[..offset].to_string();
            }
        }
        text.to_string()
    }

    /// 裁掉首尾空白，**外加 U+FEFF（BOM）**。
    ///
    /// Unicode 不把 BOM 归为空白，`char::is_whitespace` 因此不认它；
    /// 但它在工作区名字里是不可见的脏字符，留着会让同一个目录出现两种写法。
    /// 显式补上这一个码位是刻意的，不是笔误。
    ///
    /// 只有工作区走这个裁剪，`title` 不裁——标题是用户原话，不替他修。
    fn trim(text: &str) -> &str {
        text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
    }

    /// 工作区是目录的名字，不是通向它的那条路径：路径是用户自己的事。
    /// adapter 被要求给名字，但状态机不相信它真的裁过。
    fn last_segment(workspace: &str) -> String {
        let mut trimmed = workspace;
        // 长度大于 1 时才去结尾分隔符：'/' 这种根目录只剩它自己。
        while trimmed.len() > 1 && (trimmed.ends_with('/') || trimmed.ends_with('\\')) {
            trimmed = &trimmed[..trimmed.len() - 1];
        }
        let last = match trimmed.rfind(['/', '\\']) {
            Some(cut) => &trimmed[cut + 1..],
            None => trimmed,
        };
        // 像 '/' 这样的根目录没有自己的名字；保留原样，别把工作区变成空串。
        if last.is_empty() {
            trimmed.to_string()
        } else {
            last.to_string()
        }
    }
}

/// 状态机记得的一个会话的全部内容，包括它最新的那个回合。
///
/// 回合的五项（id、起始、最后观测、状态、消息）收在一个 [`TurnRecord`] 里而不是
/// 摊成五个各自可空的字段：「有回合」就是 `Option::Some`，五项要么全有要么全无
/// 这条不变量由类型担着，代码里不留一处会 panic 的解包。
#[derive(Debug, Clone)]
struct SessionState {
    id: String,

    /// 第一次看到这个会话时的时间，不是它最早的那条证据：证据按读取顺序到达，
    /// 状态机不重排。
    started_at: DateTime<Utc>,

    last_activity_at: DateTime<Utc>,
    title: Option<String>,
    workspace: Option<String>,
    model: Option<String>,

    /// 这个会话最新的那个回合；`None` 表示还没有 prompt 开过回合。
    turn: Option<TurnRecord>,
}

impl SessionState {
    fn new(id: String, at: DateTime<Utc>) -> Self {
        Self {
            id,
            started_at: at,
            last_activity_at: at,
            title: None,
            workspace: None,
            model: None,
            turn: None,
        }
    }

    /// 刷新会话活动时间，只前进不后退。
    fn touch(&mut self, at: DateTime<Utc>) {
        if at > self.last_activity_at {
            self.last_activity_at = at;
        }
    }

    /// 回合还在 agent 手上时返回它，生命周期证据对它仍然有效。
    fn open_turn(&self) -> Option<&TurnRecord> {
        self.turn.as_ref().filter(|turn| turn.is_open())
    }

    /// [`SessionState::open_turn`] 的可变版本。
    fn open_turn_mut(&mut self) -> Option<&mut TurnRecord> {
        self.turn.as_mut().filter(|turn| turn.is_open())
    }

    /// 开一个新回合，取代此前那个：消息也一并清空，免得旧答案粘到新回合上。
    fn start_turn(&mut self, id: String, at: DateTime<Utc>) {
        self.turn = Some(TurnRecord {
            id,
            started_at: at,
            observed_at: at,
            state: TurnState::Running,
            message: None,
        });
    }
}

/// 一个会话最新的那个回合。五个字段一起出现、一起消失，所以收在一个结构体里。
#[derive(Debug, Clone)]
struct TurnRecord {
    id: String,
    started_at: DateTime<Utc>,
    observed_at: DateTime<Utc>,
    state: TurnState,
    message: Option<String>,
}

impl TurnRecord {
    /// 回合还在 agent 手上，生命周期证据对它仍然有效。
    fn is_open(&self) -> bool {
        matches!(self.state, TurnState::Running)
    }

    /// 记一次对开放回合的观测，且永远不把观测时间往回拨。
    fn observe(&mut self, at: DateTime<Utc>) {
        if at > self.observed_at {
            self.observed_at = at;
        }
    }
}
