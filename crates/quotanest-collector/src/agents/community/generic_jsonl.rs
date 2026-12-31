//! 通用 JSONL 活动翻译器：覆盖采用标准 OpenAI / Anthropic / 通用 usage 字段的主流 CLI Agent
//! （Kimi CLI、DeepSeek、GLM、Goose、Kiro、Factory Droid、Qwen Code、Windsurf）。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde_json::{Map, Value};

use crate::agents::json::{int_of, object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// 从常见 `usage` / `token_usage` / `tokens` 结构中提取四项互斥 Token 计数。
pub fn extract_usage_quad(obj: &Map<String, Value>) -> Option<(u64, u64, u64, u64)> {
    let usage = object_of(obj.get("usage"))
        .or_else(|| object_of(obj.get("token_usage")))
        .or_else(|| object_of(obj.get("tokenUsage")))
        .or_else(|| object_of(obj.get("tokens")))
        .or_else(|| {
            object_of(obj.get("message")).and_then(|msg| {
                object_of(msg.get("usage"))
                    .or_else(|| object_of(msg.get("token_usage")))
                    .or_else(|| object_of(msg.get("tokens")))
            })
        })
        .or_else(|| {
            object_of(obj.get("data")).and_then(|d| {
                object_of(d.get("usage"))
                    .or_else(|| object_of(d.get("token_usage")))
                    .or_else(|| object_of(d.get("tokens")))
            })
        })?;

    let input = int_of(usage.get("input"))
        .max(int_of(usage.get("input_tokens")))
        .max(int_of(usage.get("inputTokens")))
        .max(int_of(usage.get("prompt_tokens")))
        .max(int_of(usage.get("promptTokens")));
    let output = int_of(usage.get("output"))
        .max(int_of(usage.get("output_tokens")))
        .max(int_of(usage.get("outputTokens")))
        .max(int_of(usage.get("completion_tokens")))
        .max(int_of(usage.get("completionTokens")));
    let cache_read = int_of(usage.get("cacheRead"))
        .max(int_of(usage.get("cache_read")))
        .max(int_of(usage.get("cache_read_tokens")))
        .max(int_of(usage.get("cache_read_input_tokens")))
        .max(int_of(usage.get("cached_input_tokens")))
        .max(int_of(usage.get("cached_tokens")))
        .max(int_of(usage.get("cached")))
        .max(
            object_of(usage.get("prompt_tokens_details"))
                .map_or(0, |d| int_of(d.get("cached_tokens"))),
        )
        .max(object_of(usage.get("cache")).map_or(0, |c| int_of(c.get("read"))));
    let cache_write = int_of(usage.get("cacheWrite"))
        .max(int_of(usage.get("cache_write")))
        .max(int_of(usage.get("cache_write_tokens")))
        .max(int_of(usage.get("cache_creation_input_tokens")))
        .max(int_of(usage.get("cache_creation_tokens")))
        .max(object_of(usage.get("cache")).map_or(0, |c| int_of(c.get("write"))));

    // OpenAI 兼容格式的 prompt_tokens 常包含 cached_tokens；避免双计。
    let normalized_input = if usage.contains_key("prompt_tokens") && input >= cache_read {
        input - cache_read
    } else {
        input
    };

    let total = normalized_input
        .saturating_add(output)
        .saturating_add(cache_read)
        .saturating_add(cache_write);
    (total > 0).then_some((normalized_input, output, cache_read, cache_write))
}

/// 翻译单条通用 JSONL 记录。
pub fn translate_generic_jsonl_record(default_model: &str, record: &JsonlRecord) -> Vec<Evidence> {
    let json = &record.json;
    let at = time_of(json.get("timestamp"))
        .or_else(|| time_of(json.get("created_at")))
        .or_else(|| time_of(json.get("createdAt")))
        .or_else(|| time_of(json.get("time")))
        .or_else(|| {
            json.get("timestamp")
                .and_then(Value::as_i64)
                .and_then(|ts| {
                    if ts > 10_000_000_000 {
                        DateTime::from_timestamp_millis(ts)
                    } else {
                        DateTime::from_timestamp(ts, 0)
                    }
                })
        })
        .unwrap_or(record.now);

    let session_id = text_of(json.get("session_id"))
        .or_else(|| text_of(json.get("sessionId")))
        .unwrap_or_else(|| stem(&record.path));

    let Some((input, output, cache_read, cache_write)) = extract_usage_quad(json) else {
        return Vec::new();
    };

    let model = text_of(json.get("model"))
        .or_else(|| object_of(json.get("message")).and_then(|m| text_of(m.get("model"))))
        .or_else(|| object_of(json.get("data")).and_then(|d| text_of(d.get("model"))))
        .map(|m| trim(&m).to_string())
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| default_model.to_string());

    let key = text_of(json.get("id"))
        .or_else(|| text_of(json.get("uuid")))
        .or_else(|| text_of(json.get("request_id")))
        .map(|id| format!("m:{session_id}:{id}"))
        .unwrap_or_else(|| format!("n:{}:{}", record.path, record.line_offset));

    vec![Evidence {
        session_id,
        at,
        is_sidechain: false,
        kind: EvidenceKind::TokensUsed {
            source: record.path.clone(),
            key,
            model,
            input,
            output,
            cache_read,
            cache_write,
        },
    }]
}

/// 包装 [`JsonlActivity`] 的通用多根目录活动采集器。
pub struct GenericJsonlActivity {
    inner: JsonlActivity,
}

impl GenericJsonlActivity {
    pub fn new(
        platform: Arc<dyn Platform>,
        roots: Vec<String>,
        default_model: &'static str,
    ) -> Self {
        let inner = JsonlActivity::new(
            platform,
            roots,
            Arc::new(move |record| translate_generic_jsonl_record(default_model, record)),
        );
        Self { inner }
    }
}

#[async_trait]
impl ActivityCapability for GenericJsonlActivity {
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
