//! GitHub Copilot CLI 活动采集：增量读 `~/.copilot/session-state/**/*.jsonl`。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde_json::Value;

use crate::agents::json::{int_of, object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// 翻译单条 Copilot CLI 会话 JSONL 记录。
pub fn translate_copilot_record(record: &JsonlRecord) -> Vec<Evidence> {
    let json = &record.json;
    let Some(at) = time_of(json.get("timestamp"))
        .or_else(|| time_of(json.get("createdAt")))
        .or_else(|| time_of(json.get("created_at")))
    else {
        return Vec::new();
    };

    let session_id = text_of(json.get("sessionId"))
        .or_else(|| text_of(json.get("session_id")))
        .unwrap_or_else(|| stem(&record.path));
    let mut evidence = Vec::new();
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.clone(),
        at,
        is_sidechain: false,
        kind,
    };

    let data = object_of(json.get("data")).unwrap_or(json);
    let usage = object_of(data.get("usage"))
        .or_else(|| object_of(data.get("tokenUsage")))
        .or_else(|| object_of(json.get("usage")));

    let model = text_of(data.get("model"))
        .or_else(|| text_of(json.get("model")))
        .map(|m| trim(&m).to_string())
        .filter(|m| !m.is_empty());

    if let Some(usage) = usage {
        let input = int_of(usage.get("inputTokens"))
            .max(int_of(usage.get("input_tokens")))
            .max(int_of(usage.get("prompt_tokens")))
            .max(int_of(usage.get("input")));
        let output = int_of(usage.get("outputTokens"))
            .max(int_of(usage.get("output_tokens")))
            .max(int_of(usage.get("completion_tokens")))
            .max(int_of(usage.get("output")));
        let cache_read = int_of(usage.get("cacheReadTokens"))
            .max(int_of(usage.get("cache_read_input_tokens")))
            .max(int_of(usage.get("cached_tokens")))
            .max(int_of(usage.get("cacheRead")));
        let cache_write = int_of(usage.get("cacheWriteTokens"))
            .max(int_of(usage.get("cache_creation_input_tokens")))
            .max(int_of(usage.get("cacheWrite")));
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        if total > 0 {
            let key = text_of(json.get("id"))
                .map(|id| format!("m:{session_id}:{id}"))
                .unwrap_or_else(|| format!("n:{}:{}", record.path, record.line_offset));
            evidence.push(emit(EvidenceKind::TokensUsed {
                source: record.path.clone(),
                key,
                model: model.clone().unwrap_or_else(|| "copilot".to_string()),
                input,
                output,
                cache_read,
                cache_write,
            }));
        }
    }

    let kind = json.get("type").and_then(Value::as_str).unwrap_or("");
    if kind.contains("user") {
        let turn_id =
            text_of(json.get("id")).unwrap_or_else(|| format!("t{}", at.timestamp_micros()));
        evidence.push(emit(EvidenceKind::TurnStarted { turn_id }));
    } else if kind.contains("assistant") && !kind.contains("delta") {
        let message = text_of(data.get("content"))
            .map(|t| trim(&t).to_string())
            .filter(|t| !t.is_empty());
        evidence.push(emit(EvidenceKind::TurnCompleted { message }));
    }

    evidence
}

/// Copilot CLI 活动采集能力。
pub struct CopilotActivity {
    inner: JsonlActivity,
}

impl CopilotActivity {
    pub fn new(platform: Arc<dyn Platform>, root: impl Into<String>) -> Self {
        Self {
            inner: JsonlActivity::new(
                platform,
                vec![root.into()],
                Arc::new(translate_copilot_record),
            ),
        }
    }
}

#[async_trait]
impl ActivityCapability for CopilotActivity {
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
