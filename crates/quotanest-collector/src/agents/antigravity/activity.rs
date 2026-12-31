//! Antigravity (agy) 的活动能力：增量读 `<ANTIGRAVITY_HOME>/brain` 下的 `transcript.jsonl`，
//! 把每条记录翻成公共证据。
//!
//! 这里只做翻译不做判断：回合状态、长度限制、事件去重与账本汇总全部交给 core。
//! 规则见 `docs/27-antigravity-activity.md`。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde_json::Value;

use crate::agents::json::{int_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// Antigravity 紧凑转录的固定路径后缀（归一化为正斜杠后匹配）。
/// 同目录的 `transcript_full.jsonl` 含完全相同的 token 元数据，必须跳过以免双计。
const TRANSCRIPT_SUFFIX: &str = "/.system_generated/logs/transcript.jsonl";

/// 仅接受 Antigravity 会话的 `transcript.jsonl`，跳过 `transcript_full.jsonl` 及其他杂项。
pub fn accepts_antigravity_transcript(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.ends_with(TRANSCRIPT_SUFFIX)
}

/// 从 `<...>/<conversation-id>/.system_generated/logs/transcript.jsonl` 提取会话 ID；
/// 路径不符合该层级时回退为文件名主干。
fn conversation_id_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if let Some(prefix) = normalized.strip_suffix(TRANSCRIPT_SUFFIX) {
        let trimmed = prefix.trim_end_matches('/');
        if let Some(id) = trimmed.rsplit('/').next()
            && !id.is_empty()
        {
            return id.to_string();
        }
    }
    stem(path)
}

/// 提取非负整数步骤索引。
fn step_index_of(value: Option<&Value>) -> Option<u64> {
    match value {
        Some(Value::Number(number)) => number.as_u64(),
        _ => None,
    }
}

/// 把一条 Antigravity 转录记录翻成证据列表。纯函数，无 IO、无状态。
///
/// 证据顺序固定：SessionMeta → TokensUsed → ToolActivity… →
/// TurnStarted / TurnInterrupted / TurnCompleted。
pub fn translate_antigravity_record(record: &JsonlRecord) -> Vec<Evidence> {
    let json = &record.json;
    let record_type = json.get("type").and_then(Value::as_str);
    if record_type != Some("USER_INPUT") && record_type != Some("PLANNER_RESPONSE") {
        return Vec::new();
    }
    let Some(at) = time_of(json.get("created_at")) else {
        return Vec::new();
    };

    let session_id = conversation_id_of(&record.path);
    let step_index = step_index_of(json.get("step_index"));
    let mut evidence = Vec::new();
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.clone(),
        at,
        is_sidechain: false,
        kind,
    };

    if record_type == Some("USER_INPUT") {
        let title = text_of(json.get("content"))
            .map(|text| trim(&text).to_string())
            .filter(|text| !text.is_empty());
        if title.is_some() {
            evidence.push(emit(EvidenceKind::SessionMeta {
                title,
                workspace: None,
                model: None,
                entrypoint: None,
            }));
        }
        let turn_id = step_index
            .map(|index| format!("s{index}"))
            .unwrap_or_else(|| format!("t{}", at.timestamp_micros()));
        evidence.push(emit(EvidenceKind::TurnStarted { turn_id }));
        return evidence;
    }

    // PLANNER_RESPONSE 分支。
    let model = text_of(json.get("model"))
        .map(|text| trim(&text).to_string())
        .filter(|text| !text.is_empty());
    if let Some(model_name) = model.as_ref() {
        evidence.push(emit(EvidenceKind::SessionMeta {
            title: None,
            workspace: None,
            model: Some(model_name.clone()),
            entrypoint: None,
        }));
    }

    // 实测 Antigravity 的 `input_tokens` 与 `cache_read_tokens` 严格互斥，直接映射四项互斥计数；
    // 兼容未来可能出现的 `cache_write_tokens` / `cache_creation_tokens`。
    let input = int_of(json.get("input_tokens"));
    let output = int_of(json.get("output_tokens"));
    let cache_read = int_of(json.get("cache_read_tokens"));
    let cache_write =
        int_of(json.get("cache_write_tokens")).max(int_of(json.get("cache_creation_tokens")));
    let total = input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    if let Some(model_name) = model
        && total > 0
    {
        let key = step_index
            .map(|index| format!("s:{session_id}:{index}"))
            .unwrap_or_else(|| format!("n:{}:{}", record.path, record.line_offset));
        evidence.push(emit(EvidenceKind::TokensUsed {
            source: record.path.clone(),
            key,
            model: model_name,
            input,
            output,
            cache_read,
            cache_write,
        }));
    }

    let message = text_of(json.get("content"))
        .map(|text| trim(&text).to_string())
        .filter(|text| !text.is_empty());
    let mut tool_uses = 0usize;
    if let Some(Value::Array(calls)) = json.get("tool_calls") {
        for call in calls {
            let Value::Object(call) = call else {
                continue;
            };
            tool_uses += 1;
            let tool = text_of(call.get("name")).or_else(|| text_of(call.get("tool_name")));
            evidence.push(emit(EvidenceKind::ToolActivity {
                tool,
                message: if tool_uses == 1 {
                    message.clone()
                } else {
                    None
                },
            }));
        }
    }

    let status = json.get("status").and_then(Value::as_str);
    if status == Some("ERROR") {
        evidence.push(emit(EvidenceKind::TurnInterrupted));
    } else if status == Some("DONE") && tool_uses == 0 {
        evidence.push(emit(EvidenceKind::TurnCompleted { message }));
    } else if tool_uses == 0
        && (message.is_some()
            || text_of(json.get("thinking")).is_some_and(|thinking| !trim(&thinking).is_empty()))
    {
        evidence.push(emit(EvidenceKind::ToolActivity {
            tool: None,
            message,
        }));
    }

    evidence
}

/// Antigravity 的 [`ActivityCapability`]：按固定层级定向定位 `transcript.jsonl`，
/// 复用 [`JsonlActivity`] 的增量偏移、重写撤回与逐行翻译能力。
///
/// 支持两类根目录：
/// - `brain_roots`（如 `~/.gemini/antigravity/brain`、`~/.gemini/antigravity-cli/brain`）：
///   定向检查 `<brain>/<conversation-id>/.system_generated/logs/transcript.jsonl`；
/// - `session_roots`（如 Orca 托管的 `orca/agy-sessions`）：
///   定向检查 `<sessions>/<session-id>/brain/<conversation-id>/.system_generated/logs/transcript.jsonl`，
///   跳过会话内 `builtin/`、`mcp/`、`chunks/` 等数万无关文件。
pub struct AntigravityActivity {
    platform: Arc<dyn Platform>,
    brain_roots: Vec<String>,
    session_roots: Vec<String>,
    inner: JsonlActivity,
}

impl AntigravityActivity {
    /// 单个 `brain` 目录入口（保留兼容构造）。
    pub fn new(platform: Arc<dyn Platform>, brain_directory: impl Into<String>) -> Self {
        Self::new_with_sessions(platform, vec![brain_directory.into()], Vec::new())
    }

    /// 支持同时扫描与监听多个 `brain` 目录（如桌面端与 `agy` CLI 端）。
    pub fn new_multi(platform: Arc<dyn Platform>, brain_directories: Vec<String>) -> Self {
        Self::new_with_sessions(platform, brain_directories, Vec::new())
    }

    /// 同时支持直接 `brain` 根目录与按会话分目录的 `agy-sessions` 根目录（如 Orca 托管会话）。
    pub fn new_with_sessions(
        platform: Arc<dyn Platform>,
        brain_roots: Vec<String>,
        session_roots: Vec<String>,
    ) -> Self {
        let mut watched = Vec::with_capacity(brain_roots.len() + session_roots.len());
        for root in brain_roots.iter().chain(session_roots.iter()) {
            if !watched.contains(root) {
                watched.push(root.clone());
            }
        }
        Self {
            inner: JsonlActivity::new(
                platform.clone(),
                watched,
                Arc::new(translate_antigravity_record),
            )
            .with_accepts(Arc::new(accepts_antigravity_transcript)),
            platform,
            brain_roots,
            session_roots,
        }
    }

    /// 定向列举单个 `brain` 根目录下的 `transcript.jsonl`，避免递归扫描 `steps/`、`chunks/` 等杂项。
    async fn collect_brain_transcripts(&self, brain_root: &str, out: &mut Vec<String>) {
        let fs = self.platform.fs();
        let paths = self.platform.paths();
        let Ok(conversations) = fs.list_directories(brain_root).await else {
            return;
        };
        for conv_dir in conversations {
            let transcript = paths.join(&[
                conv_dir.as_str(),
                ".system_generated",
                "logs",
                "transcript.jsonl",
            ]);
            if fs.exists(&transcript).await {
                out.push(transcript);
            }
        }
    }

    /// 定向收集全部 `brain_roots` 与 `session_roots` 下现存的 `transcript.jsonl`。
    async fn discover_transcripts(&self) -> Vec<String> {
        let fs = self.platform.fs();
        let paths = self.platform.paths();
        let mut found = Vec::new();
        for brain_root in &self.brain_roots {
            self.collect_brain_transcripts(brain_root, &mut found).await;
        }
        for session_root in &self.session_roots {
            let Ok(sessions) = fs.list_directories(session_root).await else {
                continue;
            };
            for session_dir in sessions {
                let brain_root = paths.join(&[session_dir.as_str(), "brain"]);
                self.collect_brain_transcripts(&brain_root, &mut found)
                    .await;
            }
        }
        found
    }
}

#[async_trait]
impl ActivityCapability for AntigravityActivity {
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
        let paths = self.discover_transcripts().await;
        self.inner
            .collect_paths_stream(paths, now, offset_of, emit)
            .await
    }
}
