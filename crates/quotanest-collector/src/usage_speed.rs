//! 会话日志速度线索。参考 cc-switch v4.0.4 的 RequestTimer 和 Claude parentUuid 链。
//! 只使用已入账事件，复用原翻译器的稳定键；缓存仅保留键、输出量和耗时，不保留正文。
use crate::agents::{
    antigravity::activity::translate_antigravity_record, claude::activity::translate_claude_record,
    codex::activity::CodexTranslator, pi::activity::translate_pi_record,
};
use crate::recipes::JsonlRecord;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, UsageEvent};
use quotanest_protocol::models::TokenBucket;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::time::SystemTime;

#[derive(Debug, Clone)]
pub struct SpeedBucket {
    pub start: DateTime<Utc>,
    pub vendor: String,
    pub model: String,
    pub output: u64,
    pub duration_ms: u64,
    pub samples: u64,
}
#[derive(Clone)]
struct Timing {
    output: u64,
    duration: u64,
}
struct Cached {
    size: u64,
    modified: Option<SystemTime>,
    timings: HashMap<String, Timing>,
}
#[derive(Default)]
pub struct UsageSpeedReader {
    files: HashMap<(String, String), Cached>,
}
impl UsageSpeedReader {
    pub fn read(&mut self, events: &[UsageEvent]) -> Vec<SpeedBucket> {
        let sources: HashSet<_> = events
            .iter()
            .filter(|e| matches!(e.vendor.as_str(), "codex" | "claude" | "antigravity" | "pi"))
            .map(|e| (e.vendor.clone(), e.source.clone()))
            .collect();
        self.files.retain(|key, _| sources.contains(key));
        for (vendor, path) in &sources {
            let key = (vendor.clone(), path.clone());
            let Ok(meta) = fs::metadata(path) else {
                self.files.remove(&key);
                continue;
            };
            if !meta.is_file() || !path.ends_with(".jsonl") || meta.len() > 64 * 1024 * 1024 {
                self.files.remove(&key);
                continue;
            }
            let modified = meta.modified().ok();
            if modified.is_some()
                && self
                    .files
                    .get(&key)
                    .is_some_and(|c| c.size == meta.len() && c.modified == modified)
            {
                continue;
            }
            let Ok(file) = File::open(path) else {
                self.files.remove(&key);
                continue;
            };
            // 固定本轮读取上界；日志并发追加不会让一次查询无限追读。
            match parse_timings(BufReader::new(file.take(meta.len())), vendor, path) {
                Ok(timings) => {
                    self.files.insert(
                        key,
                        Cached {
                            size: meta.len(),
                            modified,
                            timings,
                        },
                    );
                }
                Err(_) => {
                    self.files.remove(&key);
                }
            }
        }
        let mut buckets: BTreeMap<_, SpeedBucket> = BTreeMap::new();
        for event in events {
            let Some(timing) = self
                .files
                .get(&(event.vendor.clone(), event.source.clone()))
                .and_then(|c| c.timings.get(&event.key))
            else {
                continue;
            };
            // cc-switch 会话估算门槛：完整响应输出至少 200，耗时至少 1 秒；输出须与账本最终快照一致。
            if event.output < 200 || timing.output != event.output || timing.duration < 1000 {
                continue;
            }
            let start = TokenBucket::period_start(event.at);
            let bucket = buckets
                .entry((start, event.vendor.clone(), event.model.clone()))
                .or_insert_with(|| SpeedBucket {
                    start,
                    vendor: event.vendor.clone(),
                    model: event.model.clone(),
                    output: 0,
                    duration_ms: 0,
                    samples: 0,
                });
            bucket.output = bucket.output.saturating_add(event.output);
            bucket.duration_ms = bucket.duration_ms.saturating_add(timing.duration);
            bucket.samples += 1;
        }
        buckets.into_values().collect()
    }
}
fn time(value: &Map<String, Value>, vendor: &str) -> Option<i64> {
    let field = if vendor == "antigravity" {
        "created_at"
    } else {
        "timestamp"
    };
    DateTime::parse_from_rfc3339(value.get(field)?.as_str()?)
        .ok()
        .map(|t| t.timestamp_millis())
}
fn duration(start: Option<i64>, end: i64) -> Option<u64> {
    let ms = end.checked_sub(start?)?;
    (100..=3_600_000).contains(&ms).then_some(ms as u64)
}
#[derive(Default)]
struct CodexTimer {
    boundary: Option<i64>,
    start: Option<i64>,
    last_output: Option<i64>,
    tool_output: Option<i64>,
    last_usage: Option<i64>,
}
impl CodexTimer {
    fn observe(&mut self, json: &Map<String, Value>, at: i64) {
        let kind = json.get("type").and_then(Value::as_str).unwrap_or("");
        let payload = json.get("payload").unwrap_or(&Value::Null);
        let item = payload.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "event_msg" && ["task_started", "turn_aborted"].contains(&item) {
            *self = Self {
                boundary: self.boundary.max(Some(at)),
                last_usage: self.last_usage,
                ..Self::default()
            };
        } else if kind == "turn_context"
            || kind == "response_item"
                && item == "message"
                && payload.get("role").and_then(Value::as_str) != Some("assistant")
        {
            self.boundary = self.boundary.max(Some(at));
        } else if kind == "response_item" && item.ends_with("_output") {
            self.boundary = self.boundary.max(Some(at));
            if self.last_output.is_some() {
                self.tool_output = Some(at);
            }
        } else if kind == "response_item"
            && (item == "reasoning" || item == "message" || item.ends_with("_call"))
        {
            if self.start.is_none()
                && self
                    .last_usage
                    .is_some_and(|last| (0..=100).contains(&(at - last)))
            {
                return;
            }
            if self.start.is_none() {
                self.start = self.boundary;
            }
            self.last_output = Some(at);
            self.tool_output = None;
        }
    }
    fn finish(&mut self, at: i64, modern: bool) -> Option<u64> {
        let end = if !modern
            && self
                .tool_output
                .is_some_and(|tool| (0..=100).contains(&(at - tool)))
        {
            self.last_output?
        } else {
            at
        };
        let result = duration(self.start.or(self.boundary), end);
        *self = Self {
            boundary: self.boundary.max(Some(at)),
            last_usage: Some(at),
            ..Self::default()
        };
        result
    }
}
struct Node {
    parent: Option<String>,
    at: Option<i64>,
    attachment: bool,
}
fn parent_time(nodes: &HashMap<String, Node>, mut parent: Option<String>) -> Option<i64> {
    let mut visited = HashSet::new();
    while let Some(id) = parent {
        if !visited.insert(id.clone()) {
            return None;
        }
        let node = nodes.get(&id)?;
        if !node.attachment {
            return node.at;
        }
        parent = node.parent.clone();
    }
    None
}
/// 流式读取；只把时间、类型和用量交给计时器，原翻译器仅处理计量记录。
fn parse_timings(
    reader: impl BufRead,
    vendor: &str,
    path: &str,
) -> std::io::Result<HashMap<String, Timing>> {
    let translator = CodexTranslator::new();
    // 两种来源各自结算计时；旧来源的重复快照不能截断新版响应。
    let mut legacy_timer = CodexTimer::default();
    let mut modern_timer = CodexTimer::default();
    let mut nodes = HashMap::new();
    let mut parents: HashMap<String, Option<i64>> = HashMap::new();
    let mut pending_antigravity: Option<(i64, Vec<Evidence>)> = None;
    let mut timings: HashMap<String, Timing> = HashMap::new();
    let mut offset = 0;
    for line in reader.split(b'\n') {
        let line = line?;
        let line_offset = offset;
        offset += line.len() as u64 + 1;
        let Ok(Value::Object(json)) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let Some(at) = time(&json, vendor) else {
            continue;
        };
        let kind = json
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let parent = json
            .get("parentUuid")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(uuid) = json.get("uuid").and_then(Value::as_str) {
            nodes.insert(
                uuid.to_owned(),
                Node {
                    parent: parent.clone(),
                    at: Some(at),
                    attachment: kind == "attachment",
                },
            );
        }
        let record = JsonlRecord {
            path: path.to_owned(),
            json,
            line_offset,
            now: DateTime::from_timestamp_millis(at).unwrap(),
        };
        let measured = if vendor == "codex" {
            legacy_timer.observe(&record.json, at);
            modern_timer.observe(&record.json, at);
            let payload = record.json.get("payload").unwrap_or(&Value::Null);
            if kind == "token_usage_record"
                || kind == "event_msg"
                    && payload.get("type").and_then(Value::as_str) == Some("token_count")
            {
                let modern = kind == "token_usage_record";
                // 即使本条缺计时，也要更新新版/回退状态，防止后续 token_count 被重复匹配。
                let evidence = translator.translate(&record);
                let usage = if modern {
                    payload.get("usage")
                } else {
                    payload
                        .get("info")
                        .and_then(|info| info.get("last_token_usage"))
                };
                // 仅有 rate_limits、没有实际用量的周期记录不代表响应完成。
                if usage.is_some_and(Value::is_object) {
                    let timer = if modern {
                        &mut modern_timer
                    } else {
                        &mut legacy_timer
                    };
                    timer.finish(at, modern).map(|ms| (evidence, ms))
                } else {
                    None
                }
            } else {
                if kind == "session_meta"
                    || kind == "turn_context"
                    || kind == "event_msg"
                        && payload.get("type").and_then(Value::as_str)
                            == Some("thread_settings_applied")
                {
                    translator.translate(&record);
                }
                None
            }
        } else if vendor == "claude" && kind == "assistant" {
            let message = record.json.get("message").unwrap_or(&Value::Null);
            let Some(id) = message
                .get("id")
                .and_then(Value::as_str)
                .or_else(|| record.json.get("requestId").and_then(Value::as_str))
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let id = id.to_owned();
            let start = *parents.entry(id).or_insert_with(|| {
                if record
                    .json
                    .get("apiBlockIndex")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    != 0
                {
                    None
                } else {
                    parent_time(&nodes, parent)
                }
            });
            if message.get("stop_reason").and_then(Value::as_str).is_some() {
                duration(start, at).map(|ms| (translate_claude_record(&record), ms))
            } else {
                None
            }
        } else if vendor == "antigravity" {
            // Antigravity 转录中 `PLANNER_RESPONSE.created_at` 是请求开始时间；
            // 带 `tool_calls` 的已完成响应紧接下一条 `GENERIC` 工具执行步骤的 `created_at` 即响应结束时间。
            // 仅配对紧邻的 `GENERIC`，跳过 `USER_INPUT` / `SYSTEM_MESSAGE` 等含等待空闲时间的间隔。
            let settled = pending_antigravity.take().and_then(|(start, evidence)| {
                if kind == "GENERIC" {
                    duration(Some(start), at).map(|ms| (evidence, ms))
                } else {
                    None
                }
            });
            if kind == "PLANNER_RESPONSE"
                && record.json.get("status").and_then(Value::as_str) == Some("DONE")
                && record
                    .json
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .is_some_and(|calls| !calls.is_empty())
            {
                pending_antigravity = Some((at, translate_antigravity_record(&record)));
            }
            settled
        } else if vendor == "pi" {
            // Pi 的每条记录带有 `id` 与 `parentId`；助手消息的耗时取其时间戳与父节点时间戳之差。
            let parent = record
                .json
                .get("parentId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            if let Some(id) = record.json.get("id").and_then(Value::as_str) {
                nodes.insert(
                    id.to_owned(),
                    Node {
                        parent: parent.clone(),
                        at: Some(at),
                        attachment: false,
                    },
                );
            }
            if kind == "message"
                && let Some(message) = record.json.get("message").and_then(Value::as_object)
                && message.get("role").and_then(Value::as_str) == Some("assistant")
                && let Some(parent_id) = parent.as_deref()
            {
                let start = nodes.get(parent_id).and_then(|node| node.at);
                duration(start, at).map(|ms| (translate_pi_record(&record), ms))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((evidence, ms)) = measured {
            for item in evidence {
                if let Some(event) = UsageEvent::from_evidence(&item, vendor)
                    && timings
                        .get(&event.key)
                        .is_none_or(|old| event.output > old.output)
                {
                    timings.insert(
                        event.key,
                        Timing {
                            output: event.output,
                            duration: ms,
                        },
                    );
                }
            }
        }
    }
    Ok(timings)
}
