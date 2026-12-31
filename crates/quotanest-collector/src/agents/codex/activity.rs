//! Codex 的活动采集：把 rollout 日志翻成 core 的公共证据词汇。
//!
//! 设计与实测依据见 `docs/07-codex-activity.md`——映射表、token 的两个来源与去重键、
//! 子回合规则、隐私边界都在那里，**动手前先读**。
//!
//! 与 Claude 那家的**三处结构性差异**：
//!
//! - Claude 的翻译器是纯函数；Codex 的翻译器必须**按文件持状态**：token 有两个来源
//!   （新版的 `token_usage_record` 与旧版回退的 `event_msg/token_count`），新版文件里
//!   两者同时存在，都记账就把同一次响应算两遍，而两者的去重键不同（`r:` 与 `c:`），
//!   账本认不出是同一次。所以要记住「这个文件出现过 `token_usage_record` 没有」。
//! - 子回合（多 agent）只有 `task_started` 自报 `root_turn_id`，`task_complete` 与
//!   `turn_aborted` **不带**这个字段（本机 8113 条 `task_complete`、110 条 `turn_aborted`
//!   无一带它），所以子回合的 `turn_id` 也要记在每文件状态里，后续记录靠它认。
//! - 因此 [`CodexActivity`] 不只是 [`JsonlActivity`] 的转发：它在配方返回之后再走一遍
//!   批次，把「已确认是新版的文件」里那些 `c:` 证据滤掉，见
//!   [`CodexTranslator::is_superseded`]。
//!
//! 每文件状态随游标落盘（docs/21「游标」）：读前 [`CodexTranslator::load_state`] 从游标装回，
//! 读完 [`CodexTranslator::save_state`] 交出，与偏移同一次提交。内存里的表只是本轮的工作副本。

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind, is_uuid};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::agents::json::{basename, int_of, object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// rollout 日志的文件名前缀。同目录将来可能有别的 jsonl，只认这一种。
const ROLLOUT_PREFIX: &str = "rollout-";

/// rollout 日志的扩展名。
const JSONL_SUFFIX: &str = ".jsonl";

/// 新版 token 记录的账本键前缀，后面接 `response_id`。
const RESPONSE_KEY_PREFIX: &str = "r:";

/// 旧版回退的账本键前缀，后面接 `<path>:<顶层 ordinal>`。带前缀才好在
/// [`CodexTranslator::is_superseded`] 里一眼认出「这条是回退来的」。
/// `ordinal` 只在本文件内唯一，账本以 `(vendor, key)` 认事件，所以键必须带路径。
const COUNT_KEY_PREFIX: &str = "c:";

/// 两种键都取不到时的兜底前缀，后面接 `<path>:<行偏移>`：同一行重读仍是同一个键，
/// 带路径才不跨文件相撞。
const OFFSET_KEY_PREFIX: &str = "n:";

/// uuid 的长度：`8-4-4-4-12` 共 36 个字符。会话 id 从文件名主干末尾按它取。
const UUID_LENGTH: usize = 36;

/// 游标里翻译状态的格式版本。[`FileState`] 的字段或含义变了就加一：版本不符的旧状态
/// 不收，配方从文件头重翻前缀重建。
const STATE_VERSION: u32 = 1;

/// 一个 rollout 文件的翻译状态，对应已提交偏移之前的那段前缀。文件被从头重读时整个复位。
#[derive(Clone, Default, Serialize, Deserialize)]
struct FileState {
    /// 这个文件里出现过 `token_usage_record`。出现过就是新版，它的
    /// `event_msg/token_count` 一律不记账——同一次响应两条记录，记两遍就翻倍。
    has_usage_record: bool,

    /// 本次文件读取中缺 ordinal 的回退键。只供批内过滤，不属于前缀翻译状态，
    /// 不落盘；保留原有 n: 账本键，同时区别于缺 response_id 的新版 n: 记录。
    #[serde(skip)]
    fallback_count_keys: BTreeSet<String>,

    /// 已知是子回合的 `turn_id`：`task_started` 自报了 `root_turn_id` 且与 `turn_id` 不等。
    /// 之后这些 id 的 `task_complete` / `turn_aborted` / `item_completed` 都按子回合处理。
    /// 有序集合：序列化出来的状态可复现。
    sub_turns: BTreeSet<String>,

    /// 本文件最近一次看到的模型名，给 [`EvidenceKind::TokensUsed`] 分桶用。
    model: Option<String>,
}

/// 游标里的翻译状态：[`FileState`] 加格式版本，JSON 一层平铺。
#[derive(Serialize, Deserialize)]
struct SavedState {
    version: u32,
    #[serde(flatten)]
    state: FileState,
}

/// 逐行翻译 rollout 日志，按文件持状态。
///
/// [`JsonlActivity`] 的 `translate` 回调要求 `Fn`（不可变借用）且 `Send + Sync`，
/// 所以状态放在 `Mutex` 里。锁里没有 `await`，只做 JSON 取值与插表。
#[derive(Default)]
pub struct CodexTranslator {
    files: Mutex<HashMap<String, FileState>>,
}

impl CodexTranslator {
    pub fn new() -> Self {
        Self::default()
    }

    /// 锁中毒不该让采集停摆：翻译器的状态坏了最多让某个文件的版本判定退回保守值，
    /// 比整条活动线挂掉好。
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, FileState>> {
        self.files
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 把一条 rollout 记录翻成证据列表。
    ///
    /// 顶层 `type` 是一级判别，`payload.type` 是二级。认不出的记录返回空表。
    pub fn translate(&self, record: &JsonlRecord) -> Vec<Evidence> {
        let json = &record.json;
        // 时间缺失或解析不了的记录没法定位在时间轴上，整条丢弃。
        let Some(at) = time_of(json.get("timestamp")) else {
            return Vec::new();
        };
        let Some(payload) = object_of(json.get("payload")) else {
            return Vec::new();
        };
        let session_id = session_id_of(&record.path);

        let mut files = self.lock();
        // 行偏移 0 只可能来自「从文件头读」：新文件，或者重写判定命中后的重读。
        // 状态跟着复位，否则前半截的 token_count 会被上一轮留下的「新版」标记错误忽略。
        if record.line_offset == 0 {
            files.remove(&record.path);
        }
        let state = files.entry(record.path.clone()).or_default();

        let kinds = match json.get("type").and_then(Value::as_str) {
            Some("session_meta") => Self::session_meta(payload, state),
            Some("turn_context") => Self::turn_context(payload, state),
            Some("token_usage_record") => Self::usage_record(record, payload, state),
            Some("event_msg") => Self::event_msg(record, payload, state, at),
            // `response_item/*`、`world_state`、`compacted` 等不产证据：
            // `response_item` 与 `item_completed` 内容重叠，读了会重复。
            _ => Vec::new(),
        };

        kinds
            .into_iter()
            .map(|(kind, is_sidechain)| Evidence {
                session_id: session_id.clone(),
                at,
                is_sidechain,
                kind,
            })
            .collect()
    }

    /// 读 `path` 之前从游标装回它的翻译状态。能解析且版本匹配 → 装进内存表、返回 `true`；
    /// 空、版本不符或解析失败 → 从内存表删掉这个文件、返回 `false`，配方据此从文件头重翻。
    ///
    /// 每次读前都装：内存表因此从不领先于已提交的偏移——批次作废后下一轮从旧游标连同旧状态重来。
    pub fn load_state(&self, path: &str, state: Option<&str>) -> bool {
        let saved = state
            .and_then(|text| serde_json::from_str::<SavedState>(text).ok())
            .filter(|saved| saved.version == STATE_VERSION);
        let mut files = self.lock();
        match saved {
            Some(saved) => {
                files.insert(path.to_string(), saved.state);
                true
            }
            None => {
                files.remove(path);
                false
            }
        }
    }

    /// 读完 `path` 之后交出它的翻译状态，配方随新偏移写进游标。内存表里没有这个文件，
    /// 说明读到的前缀里没有一条能改状态的记录，状态就是初始值。
    pub fn save_state(&self, path: &str) -> Option<String> {
        let state = self.lock().get(path).cloned().unwrap_or_default();
        serde_json::to_string(&SavedState {
            version: STATE_VERSION,
            state,
        })
        .ok()
    }

    /// 这条证据是否被同文件的新版记录顶掉了：旧版回退来的 token 证据
    /// （c: 或本批缺 ordinal 的 n:），而它所在的文件已经确认有 `token_usage_record`。
    ///
    /// 配方是逐行流式翻译、拿不到整份文件的视角，而 `token_count` 可能排在第一条
    /// `token_usage_record` 前面（本机 58 个两者都有的文件里有 5 个如此）。所以翻译阶段
    /// 照发，等一个读取批次翻完、版本已经确定，再在 [`CodexActivity::collect`] 里滤掉。
    ///
    /// 残余风险：读取批次的边界正好切在首条 `token_count` 与首条 `token_usage_record`
    /// 之间时，前者已经交出去记过账了。版本标记按文件长存，所以窗口只有那一个批次。
    fn is_superseded(&self, evidence: &Evidence) -> bool {
        let EvidenceKind::TokensUsed { source, key, .. } = &evidence.kind else {
            return false;
        };
        self.lock().get(source).is_some_and(|state| {
            state.has_usage_record
                && (key.starts_with(COUNT_KEY_PREFIX) || state.fallback_count_keys.contains(key))
        })
    }

    /// `session_meta`：会话的工作区与入口。
    ///
    /// `workspace` 原样给完整 `cwd`，core 只留末段；`entrypoint` 取 `originator`。
    /// 另外把 `base_instructions.provenance.model` 记进状态**当账本的模型兜底**——
    /// 它不进 `SessionMeta.model`（那是会话展示的模型，按 docs/07 的映射表只认
    /// `turn_context` / `thread_settings_applied`），只在没有别的来源时给 token 分桶用。
    fn session_meta(
        payload: &Map<String, Value>,
        state: &mut FileState,
    ) -> Vec<(EvidenceKind, bool)> {
        if state.model.is_none() {
            state.model = text_of(
                object_of(payload.get("base_instructions"))
                    .and_then(|instructions| object_of(instructions.get("provenance")))
                    .and_then(|provenance| provenance.get("model")),
            );
        }
        let workspace = text_of(payload.get("cwd"));
        let entrypoint = text_of(payload.get("originator"));
        if workspace.is_none() && entrypoint.is_none() {
            return Vec::new();
        }
        vec![(
            EvidenceKind::SessionMeta {
                title: None,
                workspace,
                model: None,
                entrypoint,
            },
            false,
        )]
    }

    /// `turn_context`：这一回合用的模型。
    fn turn_context(
        payload: &Map<String, Value>,
        state: &mut FileState,
    ) -> Vec<(EvidenceKind, bool)> {
        Self::model_meta(text_of(payload.get("model")), state)
    }

    /// 模型名的公共出口：记进状态给账本用，同时发一条只带 model 的 `SessionMeta`。
    fn model_meta(model: Option<String>, state: &mut FileState) -> Vec<(EvidenceKind, bool)> {
        let Some(model) = model else {
            return Vec::new();
        };
        state.model = Some(model.clone());
        vec![(
            EvidenceKind::SessionMeta {
                title: None,
                workspace: None,
                model: Some(model),
                entrypoint: None,
            },
            false,
        )]
    }

    /// `token_usage_record`：新版的每次响应用量。见到它就把本文件标成新版。
    fn usage_record(
        record: &JsonlRecord,
        payload: &Map<String, Value>,
        state: &mut FileState,
    ) -> Vec<(EvidenceKind, bool)> {
        state.has_usage_record = true;
        let key = match text_of(payload.get("response_id")) {
            Some(response_id) => format!("{RESPONSE_KEY_PREFIX}{response_id}"),
            None => offset_key(record),
        };
        let Some(kind) = tokens_used(record, key, state, object_of(payload.get("usage"))) else {
            return Vec::new();
        };
        // 子回合的 token 照样记账：账本按模型分桶、不按会话分，子 agent 花的额度一样是钱。
        // 旁支标记对 `TokensUsed` 不影响记账——状态机在旁支判定之前就为它返回了。
        vec![(kind, is_sub_turn(payload))]
    }

    /// `event_msg`：二级判别看 `payload.type`。
    fn event_msg(
        record: &JsonlRecord,
        payload: &Map<String, Value>,
        state: &mut FileState,
        at: DateTime<Utc>,
    ) -> Vec<(EvidenceKind, bool)> {
        match payload.get("type").and_then(Value::as_str) {
            Some("task_started") => Self::task_started(payload, state, at),
            Some("task_complete") => Self::task_complete(payload, state),
            Some("turn_aborted") => Self::turn_aborted(payload, state),
            Some("item_completed") => Self::item_completed(payload, state),
            Some("token_count") => Self::token_count(record, payload, state),
            Some("thread_settings_applied") => Self::model_meta(
                text_of(
                    object_of(payload.get("thread_settings"))
                        .and_then(|settings| settings.get("model")),
                ),
                state,
            ),
            _ => Vec::new(),
        }
    }

    /// `task_started`：主回合开回合；子回合只证明还活着。
    ///
    /// 子回合判定只认「自报了 `root_turn_id` 且与 `turn_id` 不等」。**缺这个字段按主回合
    /// 处理**：本机 8229 条 `task_started` 里带它的是少数，把「没有」当成「不等」会把
    /// 几乎所有回合都判成子回合，报告里一个运行中的回合都不会有。
    fn task_started(
        payload: &Map<String, Value>,
        state: &mut FileState,
        at: DateTime<Utc>,
    ) -> Vec<(EvidenceKind, bool)> {
        if is_sub_turn(payload) {
            if let Some(turn_id) = text_of(payload.get("turn_id")) {
                state.sub_turns.insert(turn_id);
            }
            return vec![(sub_turn_activity(), true)];
        }
        // 没有 turn_id 的记录退到时间戳，同一条记录重读得到同一个 id；兜底写成 `t` 加微秒
        // epoch 的十进制整数，**不走面向人的格式化**：turnId 会进 core 那边的去重键，身份标识
        // 不该依赖「时间怎么打印」。`t` 前缀标明兜底 id，它不是 UUID 形状，键里保留会话 id。
        let turn_id = text_of(payload.get("turn_id"))
            .unwrap_or_else(|| format!("t{}", at.timestamp_micros()));
        vec![(EvidenceKind::TurnStarted { turn_id }, false)]
    }

    /// `task_complete`：主回合答完；子回合只刷新活动时间。
    ///
    /// 这条记录**不带** `root_turn_id`，只能靠 `task_started` 时记下的子回合 id 认。
    fn task_complete(payload: &Map<String, Value>, state: &FileState) -> Vec<(EvidenceKind, bool)> {
        if is_known_sub_turn(payload, state) {
            return vec![(sub_turn_activity(), true)];
        }
        vec![(
            EvidenceKind::TurnCompleted {
                message: text_of(payload.get("last_agent_message")),
            },
            false,
        )]
    }

    /// `turn_aborted`：中断不带消息，状态机保留已有文本。
    fn turn_aborted(payload: &Map<String, Value>, state: &FileState) -> Vec<(EvidenceKind, bool)> {
        if is_known_sub_turn(payload, state) {
            return vec![(sub_turn_activity(), true)];
        }
        vec![(EvidenceKind::TurnInterrupted, false)]
    }

    /// `item_completed`：用户消息给标题，agent 消息给可见文本，其余只给工具名。
    ///
    /// **隐私边界是硬的**：`CommandExecution` 的 `command` / `cwd` / `stdout` / `stderr` /
    /// `aggregated_output` / `formatted_output`、`FileChange` 的 `changes`、`ImageView` 的
    /// `path`、`WebSearch` 与 `Extension` 的 `query`、`Reasoning` 的 `summary_text` 与
    /// `raw_content`、`McpToolCall` 的 `arguments` 与 `result` 一个字都不许进证据。
    /// 报告模型里本来就没有放它们的地方（隐私靠模型不靠过滤），`ToolActivity.message`
    /// 是唯一会流出去的可见文本字段，所以它只收 `AgentMessage` 的正文。
    fn item_completed(
        payload: &Map<String, Value>,
        state: &FileState,
    ) -> Vec<(EvidenceKind, bool)> {
        let is_sidechain = is_known_sub_turn(payload, state);
        let Some(item) = object_of(payload.get("item")) else {
            return Vec::new();
        };
        let Some(item_type) = item.get("type").and_then(Value::as_str) else {
            return Vec::new();
        };
        match item_type {
            "UserMessage" => {
                // 状态机只取第一个非空 title，后面的追问覆盖不了它。
                let Some(title) = content_text(item.get("content")) else {
                    return Vec::new();
                };
                vec![(
                    EvidenceKind::SessionMeta {
                        title: Some(title),
                        workspace: None,
                        model: None,
                        entrypoint: None,
                    },
                    is_sidechain,
                )]
            }
            "AgentMessage" => vec![(
                EvidenceKind::ToolActivity {
                    tool: None,
                    message: content_text(item.get("content")),
                },
                is_sidechain,
            )],
            // 其余 item 只给工具名。`McpToolCall` 的 `tool` 是工具名不是参数，可以更具体。
            _ => vec![(
                EvidenceKind::ToolActivity {
                    tool: Some(tool_name(item_type, item)),
                    message: None,
                },
                is_sidechain,
            )],
        }
    }

    /// `event_msg/token_count`：旧版回退。
    ///
    /// 增量取 `info.last_token_usage`（不是累计的 `total_token_usage`），键用顶层
    /// `ordinal`。本文件已经确认是新版就不发——同一次响应新版另有
    /// `token_usage_record`，两条键不同，账本认不出是同一次，发了就翻倍。
    fn token_count(
        record: &JsonlRecord,
        payload: &Map<String, Value>,
        state: &mut FileState,
    ) -> Vec<(EvidenceKind, bool)> {
        if state.has_usage_record {
            return Vec::new();
        }
        let usage =
            object_of(payload.get("info")).and_then(|info| object_of(info.get("last_token_usage")));
        let key = match record.json.get("ordinal").and_then(Value::as_u64) {
            Some(ordinal) => format!("{COUNT_KEY_PREFIX}{}:{ordinal}", record.path),
            None => {
                let key = offset_key(record);
                state.fallback_count_keys.insert(key.clone());
                key
            }
        };
        tokens_used(record, key, state, usage)
            .map(|kind| vec![(kind, false)])
            .unwrap_or_default()
    }
}

/// Codex 的 [`ActivityCapability`]：用 [`JsonlActivity`] 读 `sessions` 目录，
/// 逐行交给 [`CodexTranslator`]，再把被新版顶掉的回退证据滤掉。
pub struct CodexActivity {
    inner: JsonlActivity,
    translator: Arc<CodexTranslator>,
}

impl CodexActivity {
    /// `sessions_directory` 是 `<CODEX_HOME>/sessions`，同时也是监视清单里唯一的一项。
    /// 配方内部递归列目录，正好匹配它下面的 `YYYY/MM/DD` 分层。
    ///
    /// `translator` 由调用方持有并跨探测复用（见 `CodexAdapter`）。每文件状态经配方的两个
    /// 钩子随游标往返；游标里的状态用不了时（老游标、版本不符），配方先从文件头重翻前缀重建。
    pub fn new(
        platform: Arc<dyn Platform>,
        sessions_directory: impl Into<String>,
        translator: Arc<CodexTranslator>,
    ) -> Self {
        let translate = Arc::clone(&translator);
        let load = Arc::clone(&translator);
        let save = Arc::clone(&translator);
        Self {
            inner: JsonlActivity::new(
                platform,
                vec![sessions_directory.into()],
                Arc::new(move |record| translate.translate(record)),
            )
            .with_accepts(Arc::new(accepts_rollout))
            .with_state_hooks(
                Arc::new(move |path, state| load.load_state(path, state)),
                Arc::new(move |path| save.save_state(path)),
            ),
            translator,
        }
    }
}

#[async_trait]
impl ActivityCapability for CodexActivity {
    fn watched_directories(&self) -> &[String] {
        self.inner.watched_directories()
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        let mut batch = ActivityBatch::default();
        self.collect_stream(now, offset_of, &mut |file| {
            batch.evidence.extend(file.evidence);
            batch.offsets.extend(file.offsets);
            batch.reset_sources.extend(file.reset_sources);
            true
        })
        .await?;
        Ok(batch)
    }

    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        self.inner
            .collect_stream(now, offset_of, &mut |mut batch| {
                // 一个文件完整翻译后再过滤，跨文件流式提交不改变同文件的双来源去重。
                batch
                    .evidence
                    .retain(|evidence| !self.translator.is_superseded(evidence));
                // 过滤完成即释放临时键，避免把每文件整批的回退索引常驻在翻译器里。
                let mut files = self.translator.lock();
                for path in batch.offsets.keys() {
                    if let Some(state) = files.get_mut(path) {
                        state.fallback_count_keys.clear();
                    }
                }
                drop(files);
                emit(batch)
            })
            .await
    }
}

/// 兜底账本键 `n:<path>:<行偏移>`。
fn offset_key(record: &JsonlRecord) -> String {
    format!("{OFFSET_KEY_PREFIX}{}:{}", record.path, record.line_offset)
}

/// 只收 `rollout-*.jsonl`：同目录将来可能有别的 jsonl，默认的「扩展名是 .jsonl」不够。
pub fn accepts_rollout(path: &str) -> bool {
    let name = basename(path);
    name.starts_with(ROLLOUT_PREFIX) && name.ends_with(JSONL_SUFFIX)
}

/// 会话 id 取文件名里的 uuid 段：`rollout-<ISO 时间>-<uuid>.jsonl`。
///
/// 与记录里的 `payload.session_id` 一致，而 `event_msg` 那些记录根本不带它；
/// 从文件名取，一个文件里每条记录才拿到同一个 id。取不出 uuid 就退到整个主干。
fn session_id_of(path: &str) -> String {
    let stem = stem(path);
    // `get` 而不是裸切片：多字节字符落在切点上时不能 panic，退到整个主干即可，
    // 反正 `is_uuid` 接下来也会拒掉这种切法。
    let Some(tail) = stem.get(stem.len().saturating_sub(UUID_LENGTH)..) else {
        return stem;
    };
    if is_uuid(tail) {
        return tail.to_string();
    }
    stem
}

/// 自报了 `root_turn_id` 且与 `turn_id` 不等。**缺字段不算**。
fn is_sub_turn(payload: &Map<String, Value>) -> bool {
    let Some(root_turn_id) = text_of(payload.get("root_turn_id")) else {
        return false;
    };
    text_of(payload.get("turn_id")).is_some_and(|turn_id| turn_id != root_turn_id)
}

/// 这条记录的 `turn_id` 是不是本文件已经认出来的子回合。
fn is_known_sub_turn(payload: &Map<String, Value>, state: &FileState) -> bool {
    if is_sub_turn(payload) {
        return true;
    }
    text_of(payload.get("turn_id")).is_some_and(|turn_id| state.sub_turns.contains(&turn_id))
}

/// 子回合的活动证据：不开新回合，只刷新活动时间，不带工具名也不带文本。
fn sub_turn_activity() -> EvidenceKind {
    EvidenceKind::ToolActivity {
        tool: None,
        message: None,
    }
}

/// 工具名：一般取 `item.type`；`McpToolCall` 另有 `tool`，更具体且同样只是个名字。
fn tool_name(item_type: &str, item: &Map<String, Value>) -> String {
    if item_type == "McpToolCall"
        && let Some(tool) = text_of(item.get("tool"))
    {
        return tool;
    }
    item_type.to_string()
}

/// 一次响应的用量。**模型名取不到就不发**：账本按模型分桶，没有桶名的用量没地方放，
/// 而 Claude 那家同样是「`usage` 与 `model` 都有才发」，两家对同一件事给同一个答案。
/// 实测代价为零：两级模型来源都没有的 88 个文件，token 量合计就是 0。
///
/// **四个桶与 Claude 同口径，所以输入要减掉缓存那部分**：Codex 的
/// `cached_input_tokens` 是 `input_tokens` 的子集（本机 19175 个 usage 对象无一例外，
/// 且 `total_tokens == input_tokens + output_tokens`），而账本的四个桶是互斥相加的。
/// 直接对着字段名搬会把缓存读的那部分算两遍——真机里它常占输入的九成以上。
fn tokens_used(
    record: &JsonlRecord,
    key: String,
    state: &FileState,
    usage: Option<&Map<String, Value>>,
) -> Option<EvidenceKind> {
    let model = state.model.clone()?;
    let input = int_of(usage.and_then(|usage| usage.get("input_tokens")));
    let cache_read = int_of(usage.and_then(|usage| usage.get("cached_input_tokens")));
    Some(EvidenceKind::TokensUsed {
        source: record.path.clone(),
        key,
        model,
        input: input.saturating_sub(cache_read),
        output: int_of(usage.and_then(|usage| usage.get("output_tokens"))),
        cache_read,
        cache_write: int_of(usage.and_then(|usage| usage.get("cache_write_input_tokens"))),
    })
}

/// 内容元素里的文本，按出现顺序换行拼接。
///
/// **两种元素的 `type` 大小写不一致**：实测 `AgentMessage` 写的是 `"Text"`（大写），
/// `UserMessage` 写的是 `"text"`（小写），本机 7594 条与 560 条各自如此、无一例外。
/// Codex 格式本身如此，只认一种会漏掉另一种，所以这里大小写不敏感。
fn content_text(content: Option<&Value>) -> Option<String> {
    let Some(Value::Array(elements)) = content else {
        return None;
    };
    let mut texts = Vec::new();
    for element in elements {
        let Value::Object(element) = element else {
            continue;
        };
        let is_text = element
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case("text"));
        if !is_text {
            continue;
        }
        if let Some(text) = text_of(element.get("text")) {
            let trimmed = trim(&text);
            if !trimmed.is_empty() {
                texts.push(trimmed.to_string());
            }
        }
    }
    if texts.is_empty() {
        None
    } else {
        Some(texts.join("\n"))
    }
}
