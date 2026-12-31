//! Pi 活动采集：增量读 `<PI_CODING_AGENT_DIR>/sessions/*/*.jsonl`，
//! 把每条会话与助手用量消息翻译成公共证据。
//!
//! 实测 Pi 的 `message.usage` 中 `input + output + cacheRead + cacheWrite == totalTokens`
//! （`reasoning` 已含于 `output`），四项严格互斥，直接映射，不重复叠加。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde_json::{Map, Value};

use crate::agents::json::{basename, int_of, object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// 从 Pi 会话文件名提取稳定的会话 ID。
///
/// 文件名通常形如 `2026-12-15T02-59-34-369Z_01a277a4-1f61-7508-87d4-9431f09d06fc.jsonl`，
/// 取最后一个 `_` 后半段作为会话 ID；不符合时回退为文件名主干。
pub fn pi_session_id_of(path: &str) -> String {
    let base = stem(path);
    if let Some((_, suffix)) = base.rsplit_once('_')
        && !suffix.is_empty()
    {
        return suffix.to_string();
    }
    base
}

/// 从消息 `content`（字符串或内容块数组）提取首段非空可见文本。
fn extract_message_text(content: Option<&Value>) -> Option<String> {
    match content {
        Some(Value::String(text)) => {
            let trimmed = trim(text);
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Some(Value::Array(items)) => {
            for item in items {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                if obj.get("type").and_then(Value::as_str) == Some("text")
                    && let Some(text) = text_of(obj.get("text"))
                {
                    let trimmed = trim(&text);
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// 从助手消息 `content` 中提取工具调用名列表。
fn extract_tool_calls(content: Option<&Value>) -> Vec<Option<String>> {
    let Some(Value::Array(items)) = content else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let kind = obj.get("type").and_then(Value::as_str);
        if matches!(kind, Some("toolCall" | "tool_use" | "toolUse")) {
            let name = text_of(obj.get("name")).or_else(|| text_of(obj.get("toolName")));
            names.push(name);
        }
    }
    names
}

/// 将一条 Pi JSONL 记录翻成公共证据列表。纯函数，无 IO、无状态。
pub fn translate_pi_record(record: &JsonlRecord) -> Vec<Evidence> {
    let json = &record.json;
    let Some(record_type) = json.get("type").and_then(Value::as_str) else {
        return Vec::new();
    };
    let Some(at) = time_of(json.get("timestamp")) else {
        return Vec::new();
    };

    let session_id = pi_session_id_of(&record.path);
    let mut evidence = Vec::new();
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.clone(),
        at,
        is_sidechain: false,
        kind,
    };

    match record_type {
        "session" => {
            let workspace = text_of(json.get("cwd"))
                .map(|cwd| basename(&cwd).to_string())
                .filter(|name| !name.is_empty());
            if workspace.is_some() {
                evidence.push(emit(EvidenceKind::SessionMeta {
                    title: None,
                    workspace,
                    model: None,
                    entrypoint: Some("pi".to_string()),
                }));
            }
            evidence
        }
        "model_change" => {
            let model = text_of(json.get("modelId"))
                .or_else(|| text_of(json.get("model")))
                .map(|m| trim(&m).to_string())
                .filter(|m| !m.is_empty());
            if model.is_some() {
                evidence.push(emit(EvidenceKind::SessionMeta {
                    title: None,
                    workspace: None,
                    model,
                    entrypoint: None,
                }));
            }
            evidence
        }
        "message" => {
            let Some(message) = object_of(json.get("message")) else {
                return evidence;
            };
            translate_pi_message(record, json, message, &session_id, at)
        }
        _ => evidence,
    }
}

fn translate_pi_message(
    record: &JsonlRecord,
    json: &Map<String, Value>,
    message: &Map<String, Value>,
    session_id: &str,
    at: DateTime<Utc>,
) -> Vec<Evidence> {
    let mut evidence = Vec::new();
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.to_string(),
        at,
        is_sidechain: false,
        kind,
    };

    let role = message.get("role").and_then(Value::as_str);
    let entry_id = text_of(json.get("id"));

    if role == Some("user") {
        let title = extract_message_text(message.get("content"));
        if title.is_some() {
            evidence.push(emit(EvidenceKind::SessionMeta {
                title,
                workspace: None,
                model: None,
                entrypoint: None,
            }));
        }
        let turn_id = entry_id.unwrap_or_else(|| format!("t{}", at.timestamp_micros()));
        evidence.push(emit(EvidenceKind::TurnStarted { turn_id }));
        return evidence;
    }

    if role != Some("assistant") {
        return evidence;
    }

    let model = text_of(message.get("model"))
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

    if let Some(usage) = object_of(message.get("usage")) {
        let input = int_of(usage.get("input")).max(int_of(usage.get("inputTokens")));
        let output = int_of(usage.get("output")).max(int_of(usage.get("outputTokens")));
        let cache_read = int_of(usage.get("cacheRead")).max(int_of(usage.get("cacheReadTokens")));
        let cache_write =
            int_of(usage.get("cacheWrite")).max(int_of(usage.get("cacheWriteTokens")));
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        if total > 0 {
            let model_name = model.unwrap_or_else(|| "unknown".to_string());
            let key = entry_id
                .as_deref()
                .map(|id| format!("m:{session_id}:{id}"))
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
    }

    let text = extract_message_text(message.get("content"));
    let tool_calls = extract_tool_calls(message.get("content"));
    for (idx, tool) in tool_calls.iter().enumerate() {
        evidence.push(emit(EvidenceKind::ToolActivity {
            tool: tool.clone(),
            message: if idx == 0 { text.clone() } else { None },
        }));
    }

    let stop_reason = message.get("stopReason").and_then(Value::as_str);
    match stop_reason {
        Some("aborted" | "error") => evidence.push(emit(EvidenceKind::TurnInterrupted)),
        Some("toolUse") => {
            if tool_calls.is_empty() {
                evidence.push(emit(EvidenceKind::ToolActivity {
                    tool: None,
                    message: text,
                }));
            }
        }
        Some(_) if tool_calls.is_empty() => {
            evidence.push(emit(EvidenceKind::TurnCompleted { message: text }));
        }
        None if tool_calls.is_empty() && text.is_some() => {
            evidence.push(emit(EvidenceKind::TurnCompleted { message: text }));
        }
        _ => {}
    }

    evidence
}

/// Pi 的活动采集能力：包装 [`JsonlActivity`]。
pub struct PiActivity {
    inner: JsonlActivity,
}

impl PiActivity {
    pub fn new(platform: Arc<dyn Platform>, sessions_root: impl Into<String>) -> Self {
        let inner = JsonlActivity::new(
            platform,
            vec![sessions_root.into()],
            Arc::new(translate_pi_record),
        );
        Self { inner }
    }
}

#[async_trait]
impl ActivityCapability for PiActivity {
    fn watched_directories(&self) -> &[String] {
        self.inner.watched_directories()
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        self.inner.collect(now, offset_of).await
    }

    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        self.inner.collect_stream(now, offset_of, emit).await
    }
}
