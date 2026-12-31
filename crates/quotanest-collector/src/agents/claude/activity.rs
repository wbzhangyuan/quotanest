//! Claude Code 的活动能力：增量读 `<配置目录>/projects` 下的转录，把每条记录翻成公共证据。
//!
//! 翻译规则来自 docs/05-server-architecture.md「实现顺序」第 3 步的批次 4 裁定。
//! 这里只做翻译：回合状态、标题与消息的长度限制、事件去重、token 累加全部由 core 统一判定。
//!
//! [`ClaudeActivity`] 持有整个 `Arc<dyn Platform>` 而不是单独的文件系统句柄：
//! `Platform::fs()` 返回借用，长期存活的能力对象持不住。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult,
};
use serde_json::{Map, Value};

use crate::agents::json::{basename, int_of, is_present, object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonlActivity, JsonlRecord};

/// API 出错时 Claude Code 会自己写一条占位 assistant 记录，模型名固定是它。
/// 这种记录没有真实用量，也不是回合生命周期的证据。
const SYNTHETIC_MODEL: &str = "<synthetic>";

/// 用户中断时桌面端写进用户记录的固定前缀。
const INTERRUPTED_PREFIX: &str = "[Request interrupted";

/// 把一条 Claude Code 转录记录翻成证据列表。纯函数，每条记录独立；
/// 回合状态与长度限制都交给 core，这里只做翻译。
///
/// 证据顺序固定：SessionMeta → TokensUsed → ToolActivity… →
/// TurnStarted / TurnInterrupted / TurnCompleted。
pub fn translate_claude_record(record: &JsonlRecord) -> Vec<Evidence> {
    let json = &record.json;
    let record_type = json.get("type").and_then(Value::as_str);
    // summary、ai-title 与各种系统记录不带回合证据。
    if record_type != Some("user") && record_type != Some("assistant") {
        return Vec::new();
    }
    let is_user = record_type == Some("user");
    // 时间缺失或解析不了的记录没法定位在时间轴上，整条丢弃。
    let Some(at) = time_of(json.get("timestamp")) else {
        return Vec::new();
    };

    let message = object_of(json.get("message"));
    let model = text_of(message.and_then(|message| message.get("model")));
    let is_synthetic = model.as_deref() == Some(SYNTHETIC_MODEL);
    // sessionId 缺失时退到文件名主干：转录文件名就是会话 id。
    let session_id = text_of(json.get("sessionId")).unwrap_or_else(|| stem(&record.path));
    let is_sidechain = detect_sidechain(record, json, is_synthetic);

    // user 记录的 prompt 文本要先算出来：SessionMeta 的 title 只在 prompt 记录上给。
    let is_meta = is_user && json.get("isMeta") == Some(&Value::Bool(true));
    let prompt_text = if is_user && !is_meta {
        prompt_text_of(message.and_then(|message| message.get("content")))
    } else {
        None
    };
    let is_interrupt = prompt_text
        .as_deref()
        .is_some_and(|text| text.starts_with(INTERRUPTED_PREFIX));
    // 中断标记不是用户的提示语，不能当标题。
    let title = if is_interrupt {
        None
    } else {
        prompt_text.clone()
    };

    let mut evidence = Vec::new();
    // 公共字段每条证据都一样，收进一个小工厂免得逐条重复。
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.clone(),
        at,
        is_sidechain,
        kind,
    };

    // 一、会话事实。四个字段都为空时不发：一条什么都不带的 SessionMeta 只会
    // 让状态机多走一遍空转。synthetic 记录例外：它的 model 不算数（那不是真用过的
    // 模型），但它是这条记录唯一的证据，总要发一条来刷新活动时间。
    let workspace = text_of(json.get("cwd"));
    let entrypoint = text_of(json.get("entrypoint"));
    let meta_model = if is_synthetic { None } else { model.clone() };
    if workspace.is_some()
        || entrypoint.is_some()
        || meta_model.is_some()
        || title.is_some()
        || is_synthetic
    {
        evidence.push(emit(EvidenceKind::SessionMeta {
            title,
            // workspace 原样给完整路径，core 只留末段。
            workspace,
            model: meta_model,
            entrypoint,
        }));
    }

    if is_user {
        // 元信息记录不是用户真实输入，工具结果也不是；两者都只刷新会话事实。
        if is_meta || prompt_text.is_none() {
            return evidence;
        }
        if is_interrupt {
            evidence.push(emit(EvidenceKind::TurnInterrupted));
        } else {
            // uuid 是回合的稳定 id；没有 uuid 的老记录退到时间戳，同一条记录重读得到同一个 id。
            // 兜底写成 `t` 加微秒 epoch 的十进制整数，**不走面向人的格式化**：turnId 会进 core
            // 那边的去重键，让一个身份标识依赖「时间怎么打印」，等于把展示格式变成持久化契约，
            // 改一次线上形状就认不出同一个回合。`t` 前缀标明兜底 id，它不是 UUID 形状，键里保留会话 id。
            let turn_id =
                text_of(json.get("uuid")).unwrap_or_else(|| format!("t{}", at.timestamp_micros()));
            evidence.push(emit(EvidenceKind::TurnStarted { turn_id }));
        }
        return evidence;
    }

    // assistant 分支。synthetic 只刷新活动时间：没有用量，也不是回合证据。
    if is_synthetic {
        return evidence;
    }
    // 没有 message 的残缺行同样只刷新会话事实：不能凭空补一条「运行中」的活动，
    // 那会把等待确认的回合拨回运行中。
    let Some(message) = message else {
        return evidence;
    };

    // 二、token。同一次响应会被写成多行、usage 重复，键让账本幂等地只算一次。
    let usage = object_of(message.get("usage"));
    if let (Some(usage), Some(model)) = (usage, model.as_ref()) {
        evidence.push(emit(EvidenceKind::TokensUsed {
            source: record.path.clone(),
            key: usage_key(record, Some(message)),
            model: model.clone(),
            input: int_of(usage.get("input_tokens")),
            output: int_of(usage.get("output_tokens")),
            cache_read: int_of(usage.get("cache_read_input_tokens")),
            cache_write: int_of(usage.get("cache_creation_input_tokens")),
        }));
    }

    // 三、工具调用，每块一条。记录里最后一段文本挂在第一条 ToolActivity 上：
    // 穿插在工具调用之间的 assistant 文本也刷新回合消息（与参考项目一致），
    // 回合若在此后被中断，客户端仍能看到它最后说了什么。
    let content = message.get("content");
    let text = assistant_text(content);
    let mut tool_uses = 0usize;
    if let Some(Value::Array(blocks)) = content {
        for block in blocks {
            let Value::Object(block) = block else {
                continue;
            };
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }
            tool_uses += 1;
            evidence.push(emit(EvidenceKind::ToolActivity {
                tool: text_of(block.get("name")),
                message: if tool_uses == 1 { text.clone() } else { None },
            }));
        }
    }

    // 四、终态。只有 end_turn / stop_sequence 算答完；其它 stop_reason 又没有
    // tool_use 块时补一条无名活动，让回合在状态机里保持运行中。
    let stop = message.get("stop_reason").and_then(Value::as_str);
    if stop == Some("end_turn") || stop == Some("stop_sequence") {
        evidence.push(emit(EvidenceKind::TurnCompleted { message: text }));
    } else if tool_uses == 0 {
        evidence.push(emit(EvidenceKind::ToolActivity {
            tool: None,
            message: text,
        }));
    }

    evidence
}

/// Claude Code 的 [`ActivityCapability`]：用 [`JsonlActivity`] 读 projects 目录，
/// 逐行交给 [`translate_claude_record`]。
pub struct ClaudeActivity {
    inner: JsonlActivity,
}

impl ClaudeActivity {
    /// `projects_directory` 是 `<配置目录>/projects`，同时也是监视清单里唯一的一项。
    pub fn new(platform: Arc<dyn Platform>, projects_directory: impl Into<String>) -> Self {
        Self {
            inner: JsonlActivity::new(
                platform,
                vec![projects_directory.into()],
                Arc::new(translate_claude_record),
            ),
        }
    }
}

#[async_trait]
impl ActivityCapability for ClaudeActivity {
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

/// 旁支判定，五条任一成立：记录自报、带子 agent 标识、落在 `subagents/` 目录下、
/// 文件名以 `agent-` 开头、或者是 synthetic 占位消息。
///
/// 本机 Claude Code 2.1.278 的子 agent 转录（`<会话>/subagents/agent-*.jsonl`）
/// 记录里带的是父会话的 `sessionId`，同时自报 `isSidechain: true` 与 `agentId`，
/// 路径与文件名两条是给老版本与别的写法兜底。
fn detect_sidechain(record: &JsonlRecord, json: &Map<String, Value>, is_synthetic: bool) -> bool {
    if json.get("isSidechain") == Some(&Value::Bool(true)) {
        return true;
    }
    // 缺键与显式 null 都算没有。
    if is_present(json.get("agentId")) || is_present(json.get("parentSessionId")) {
        return true;
    }
    // Windows 上路径是反斜杠，统一成正斜杠再比。
    let path = record.path.replace('\\', "/");
    if path.contains("/subagents/") {
        return true;
    }
    if basename(&path).starts_with("agent-") {
        return true;
    }
    is_synthetic
}

/// 账本键三级回退：同一次响应的多行记录 `message.id` 相同，键因此幂等；
/// 没有 id 退到请求 id，都没有才退到 `n:<path>:<行偏移>`（同一行重读仍是同一个键）。
///
/// 账本以 `(vendor, key)` 认事件：`m:`、`r:` 是全局 id，同一条消息被抄进几个文件都是同一次；
/// 兜底的行偏移只在本文件内有意义，所以必须带路径，否则两个文件同一偏移会撞成一条。
fn usage_key(record: &JsonlRecord, message: Option<&Map<String, Value>>) -> String {
    if let Some(id) = text_of(message.and_then(|message| message.get("id"))) {
        return format!("m:{id}");
    }
    if let Some(request_id) = text_of(record.json.get("requestId")) {
        return format!("r:{request_id}");
    }
    format!("n:{}:{}", record.path, record.line_offset)
}

/// 用户消息的 content 可能是纯字符串，也可能是分段数组；数组里混有 `tool_result`
/// 时这条是工具结果而不是用户输入，返回 `None`。空文本同样不算 prompt。
fn prompt_text_of(content: Option<&Value>) -> Option<String> {
    match content {
        Some(Value::String(content)) => {
            let text = trim(content);
            if text.is_empty() {
                None
            } else {
                Some(text.to_string())
            }
        }
        Some(Value::Array(blocks)) => {
            if blocks
                .iter()
                .any(|block| block_type(block) == Some("tool_result"))
            {
                return None;
            }
            let mut texts = Vec::new();
            for block in blocks {
                if block_type(block) != Some("text") {
                    continue;
                }
                let Some(Value::String(text)) = block.get("text") else {
                    continue;
                };
                let trimmed = trim(text);
                if !trimmed.is_empty() {
                    texts.push(trimmed.to_string());
                }
            }
            if texts.is_empty() {
                None
            } else {
                Some(texts.join("\n"))
            }
        }
        _ => None,
    }
}

/// assistant 消息可能有多段文本（穿插工具调用），取最后一段——通常是给用户看的收尾。
/// 没有文本块或文本为空时返回 `None`，让状态机保留此前看到的消息。
fn assistant_text(content: Option<&Value>) -> Option<String> {
    match content {
        Some(Value::String(text)) => {
            if text.is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
        Some(Value::Array(blocks)) => {
            let mut last: Option<String> = None;
            for block in blocks {
                if block_type(block) != Some("text") {
                    continue;
                }
                // 空串也覆盖前一段：取的是「最后一段文本」，空不空最后统一判。
                if let Some(Value::String(text)) = block.get("text") {
                    last = Some(text.clone());
                }
            }
            last.filter(|text| !text.is_empty())
        }
        _ => None,
    }
}

/// content 数组里一个块的 `type`；块不是对象时为 `None`。
fn block_type(block: &Value) -> Option<&str> {
    match block {
        Value::Object(block) => block.get("type").and_then(Value::as_str),
        _ => None,
    }
}
