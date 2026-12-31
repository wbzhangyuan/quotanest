//! `translate_claude_record` 与 `ClaudeActivity` 的用例。
//!
//! 端到端那一条读的是 `fixtures/claude/transcripts/` 里的真机脱敏夹具。
//! 断言证据种类用下面的 [`kind_name`]，断言完整内容用 [`describe`]。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_collector::agents::claude::activity::{ClaudeActivity, translate_claude_record};
use quotanest_collector::recipes::JsonlRecord;
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{ActivityBatch, ActivityCapability, ReadOffset};
use quotanest_core::testing::FakePlatform;
use serde_json::{Map, Value, json};

mod common;
use common::object;

const MAIN_PATH: &str = "/projects/-work-repo/s-1.jsonl";
const TS: &str = "2026-09-19T03:00:00Z";

/// 记录里的那一刻，`ts` 解析出来的值。
fn at() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 3, 0, 0)
}

/// 本轮采集的时间。
fn now() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 4, 0, 0)
}

/// 一条最小的 user 记录：只有会话字段与 `message.content`。
fn user(content: Value) -> Map<String, Value> {
    object(json!({
        "type": "user",
        "sessionId": "s-1",
        "cwd": "/work/repo",
        "entrypoint": "cli",
        "timestamp": TS,
        "uuid": "u-1",
        "message": {"role": "user", "content": content},
    }))
}

/// 一条最小的 assistant 记录，可选字段用链式填。
#[derive(Clone)]
struct Assistant {
    content: Option<Value>,
    stop: Option<&'static str>,
    usage: Option<Value>,
    model: Option<&'static str>,
    message_id: Option<&'static str>,
}

impl Default for Assistant {
    fn default() -> Self {
        Self {
            content: None,
            stop: None,
            usage: None,
            model: Some("claude-opus-5"),
            message_id: Some("msg-1"),
        }
    }
}

impl Assistant {
    fn build(self) -> Map<String, Value> {
        let mut message = Map::new();
        message.insert("role".to_string(), json!("assistant"));
        if let Some(model) = self.model {
            message.insert("model".to_string(), json!(model));
        }
        if let Some(id) = self.message_id {
            message.insert("id".to_string(), json!(id));
        }
        if let Some(stop) = self.stop {
            message.insert("stop_reason".to_string(), json!(stop));
        }
        if let Some(content) = self.content {
            message.insert("content".to_string(), content);
        }
        if let Some(usage) = self.usage {
            message.insert("usage".to_string(), usage);
        }
        object(json!({
            "type": "assistant",
            "sessionId": "s-1",
            "cwd": "/work/repo",
            "entrypoint": "cli",
            "timestamp": TS,
            "uuid": "a-1",
            "message": Value::Object(message),
        }))
    }
}

fn assistant() -> Assistant {
    Assistant::default()
}

fn record(json: Map<String, Value>, path: &str, line_offset: u64) -> JsonlRecord {
    JsonlRecord {
        path: path.to_string(),
        json,
        line_offset,
        now: now(),
    }
}

fn translate(json: Map<String, Value>) -> Vec<Evidence> {
    translate_claude_record(&record(json, MAIN_PATH, 0))
}

fn translate_at(json: Map<String, Value>, path: &str, line_offset: u64) -> Vec<Evidence> {
    translate_claude_record(&record(json, path, line_offset))
}

/// 每条证据说的是哪件事（只取变体名，不含字段）。
fn kind_name(evidence: &Evidence) -> &'static str {
    match evidence.kind {
        EvidenceKind::SessionMeta { .. } => "SessionMeta",
        EvidenceKind::TurnStarted { .. } => "TurnStarted",
        EvidenceKind::TurnCompleted { .. } => "TurnCompleted",
        EvidenceKind::TurnInterrupted => "TurnInterrupted",
        EvidenceKind::ToolActivity { .. } => "ToolActivity",
        EvidenceKind::TokensUsed { .. } => "TokensUsed",
    }
}

fn kinds(evidence: &[Evidence]) -> Vec<&'static str> {
    evidence.iter().map(kind_name).collect()
}

/// 唯一那条 `SessionMeta` 的四个字段。
fn meta_of(
    evidence: &[Evidence],
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let metas: Vec<_> = evidence
        .iter()
        .filter_map(|e| match &e.kind {
            EvidenceKind::SessionMeta {
                title,
                workspace,
                model,
                entrypoint,
            } => Some((
                title.clone(),
                workspace.clone(),
                model.clone(),
                entrypoint.clone(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(metas.len(), 1, "期望恰好一条 SessionMeta");
    metas.into_iter().next().unwrap()
}

/// 把证据压成一行好断言的描述，顺序与字段一起比。
fn describe(evidence: &Evidence) -> String {
    let side = evidence.is_sidechain;
    let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "null".to_string());
    match &evidence.kind {
        EvidenceKind::SessionMeta {
            title,
            workspace,
            model,
            entrypoint,
        } => format!(
            "meta(title:{},workspace:{},entrypoint:{},model:{},side:{side})",
            text(title),
            text(workspace),
            text(entrypoint),
            text(model)
        ),
        EvidenceKind::TokensUsed {
            key,
            model,
            input,
            output,
            cache_read,
            cache_write,
            ..
        } => {
            format!("tokens({key},{model},{input}/{output}/{cache_read}/{cache_write},side:{side})")
        }
        EvidenceKind::ToolActivity { tool, .. } => format!("tool({},side:{side})", text(tool)),
        EvidenceKind::TurnStarted { turn_id } => format!("started({turn_id},side:{side})"),
        EvidenceKind::TurnCompleted { message } => {
            format!("completed({},side:{side})", text(message))
        }
        EvidenceKind::TurnInterrupted => format!("interrupted(side:{side})"),
    }
}

fn described(evidence: &[Evidence]) -> Vec<String> {
    evidence.iter().map(describe).collect()
}

/// 唯一那条 `TokensUsed`。
fn tokens_of(evidence: &[Evidence]) -> &EvidenceKind {
    let tokens: Vec<_> = evidence
        .iter()
        .filter(|e| matches!(e.kind, EvidenceKind::TokensUsed { .. }))
        .collect();
    assert_eq!(tokens.len(), 1, "期望恰好一条 TokensUsed");
    &tokens[0].kind
}

fn usage_key_of(evidence: &[Evidence]) -> String {
    match tokens_of(evidence) {
        EvidenceKind::TokensUsed { key, .. } => key.clone(),
        _ => unreachable!(),
    }
}

// ============================================================== user 记录

#[test]
fn prompt_开回合_session_meta_带_title_workspace_entrypoint_turn_id_取_uuid() {
    let evidence = translate(user(json!("tidy the parser")));

    assert_eq!(kinds(&evidence), ["SessionMeta", "TurnStarted"]);
    let (title, workspace, model, entrypoint) = meta_of(&evidence);
    assert_eq!(title.as_deref(), Some("tidy the parser"));
    // workspace 原样给完整路径，只留末段是 core 的事。
    assert_eq!(workspace.as_deref(), Some("/work/repo"));
    assert_eq!(entrypoint.as_deref(), Some("cli"));
    assert_eq!(model, None);
    assert_eq!(evidence[0].session_id, "s-1");
    assert_eq!(evidence[0].at, at());
    assert!(!evidence[0].is_sidechain);
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: "u-1".to_string()
        }
    );
    assert_eq!(evidence[1].at, at());
}

#[test]
fn 缺_uuid_时_turn_id_退到_t_加时刻的微秒_epoch() {
    let mut json = user(json!("go"));
    json.remove("uuid");

    let evidence = translate(json);

    // 2026-09-19T03:00:00Z 的微秒 epoch，前缀 `t` 让 core 的键函数认出这是兜底 id。
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: "t1789786800000000".to_string()
        }
    );
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: format!("t{}", at().timestamp_micros())
        }
    );
}

#[test]
fn 带微秒的时间戳_turn_id_保住微秒() {
    // 真实转录里的时间戳绝大多数带微秒；微秒丢了，core 那边按 turnId 去重
    // 就会把两个回合当成同一个。
    let mut json = user(json!("go"));
    json.remove("uuid");
    json.insert(
        "timestamp".to_string(),
        json!("2026-09-19T03:00:00.583134Z"),
    );

    let evidence = translate(json);

    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: "t1789786800583134".to_string()
        }
    );
}

#[test]
fn turn_id_是_t_加纯整数_原始时间串一个字符都不许漏进来() {
    // 禁令：绝不把原始时间戳字符串拼进键。Claude 转录目前写 `…Z`，看起来
    // 「反正一样」——而同一份 `fixtures/claude/get_usage_2.1.278.jsonl` 里的
    // resets_at 写的就是 `+00:00`，偏移量写法在这条线上真实存在。
    //
    // 改成微秒 epoch 之后这件事从「记得先 parse 再 format」升级成了**结构上做不到**：
    // 一个十进制整数里装不下 `+00:00`、`Z` 或任何别的写法。这条用例因此钉的是
    // **性质**（`t` 之后全是数字）而不是某个字面量——谁把格式化字符串换回来，它立刻红。
    let mut json = user(json!("go"));
    json.remove("uuid");
    json.insert(
        "timestamp".to_string(),
        json!("2026-09-19T03:00:00.284245+00:00"),
    );

    let evidence = translate(json);

    let EvidenceKind::TurnStarted { turn_id } = &evidence[1].kind else {
        panic!("期望 TurnStarted，收到 {:?}", evidence[1].kind);
    };
    assert_eq!(turn_id, "t1789786800284245");
    assert!(
        turn_id
            .strip_prefix('t')
            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit() || b == b'-')),
        "turnId 不是 t 加纯整数：{turn_id}"
    );
}

#[test]
fn 非零偏移量的时间戳先归一到_utc_再进_turn_id() {
    // `+08:00` 的写法要落到同一个瞬间上；这条守住「真的转了时区」——
    // 同一瞬间无论源串怎么写，epoch 必须是同一个数。
    let mut json = user(json!("go"));
    json.remove("uuid");
    json.insert(
        "timestamp".to_string(),
        json!("2026-09-19T11:00:00.000+08:00"),
    );

    let evidence = translate(json);

    assert_eq!(evidence[0].at, at(), "11:00+08:00 就是 03:00Z");
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: "t1789786800000000".to_string()
        }
    );
}

#[test]
fn content_数组里的_text_块换行拼接成_prompt() {
    let evidence = translate(user(json!([
        {"type": "text", "text": " first "},
        {"type": "text", "text": "second"},
    ])));

    assert_eq!(meta_of(&evidence).0.as_deref(), Some("first\nsecond"));
    assert_eq!(kind_name(&evidence[1]), "TurnStarted");
}

#[test]
fn content_数组含_tool_result_不是_prompt_只发_session_meta() {
    let evidence = translate(user(json!([
        {"type": "text", "text": "here it is"},
        {"type": "tool_result", "content": "ok"},
    ])));

    assert_eq!(kinds(&evidence), ["SessionMeta"]);
    assert_eq!(meta_of(&evidence).0, None);
}

#[test]
fn 空文本不是_prompt() {
    let evidence = translate(user(json!("   ")));

    assert_eq!(kinds(&evidence), ["SessionMeta"]);
    assert_eq!(meta_of(&evidence).0, None);
}

#[test]
fn is_meta_只发_session_meta() {
    let mut json = user(json!("caveat text"));
    json.insert("isMeta".to_string(), json!(true));

    let evidence = translate(json);

    assert_eq!(kinds(&evidence), ["SessionMeta"]);
    assert_eq!(meta_of(&evidence).0, None);
}

#[test]
fn request_interrupted_发_turn_interrupted_且不当标题() {
    let evidence = translate(user(json!("[Request interrupted by user]")));

    assert_eq!(kinds(&evidence), ["SessionMeta", "TurnInterrupted"]);
    assert_eq!(meta_of(&evidence).0, None);
    assert_eq!(evidence[1].at, at());
}

// ========================================================= assistant 记录

#[test]
fn end_turn_发_turn_completed_message_取最后一个_text_块() {
    let evidence = translate(
        assistant()
            .with_stop("end_turn")
            .with_content(json!([
                {"type": "text", "text": "thinking"},
                {"type": "text", "text": "all set"},
            ]))
            .build(),
    );

    assert_eq!(kinds(&evidence), ["SessionMeta", "TurnCompleted"]);
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::TurnCompleted {
            message: Some("all set".to_string())
        }
    );
    // model 来自 message.model，title 只在 prompt 记录上给。
    let (title, _, model, _) = meta_of(&evidence);
    assert_eq!(model.as_deref(), Some("claude-opus-5"));
    assert_eq!(title, None);
}

#[test]
fn stop_sequence_同样发_turn_completed() {
    let evidence = translate(
        assistant()
            .with_stop("stop_sequence")
            .with_content(json!([{"type": "text", "text": "done"}]))
            .build(),
    );

    assert_eq!(
        evidence.last().unwrap().kind,
        EvidenceKind::TurnCompleted {
            message: Some("done".to_string())
        }
    );
}

#[test]
fn 每个_tool_use_块一条_tool_activity_带块的_name() {
    let evidence = translate(
        assistant()
            .with_stop("tool_use")
            .with_content(json!([
                {"type": "text", "text": "checking"},
                {"type": "tool_use", "name": "Read"},
                {"type": "tool_use", "name": "Bash"},
            ]))
            .build(),
    );

    assert_eq!(
        kinds(&evidence),
        ["SessionMeta", "ToolActivity", "ToolActivity"]
    );
    let tools: Vec<_> = evidence
        .iter()
        .filter_map(|e| match &e.kind {
            EvidenceKind::ToolActivity { tool, .. } => Some(tool.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(tools, [Some("Read".to_string()), Some("Bash".to_string())]);
}

#[test]
fn stop_reason_为_tool_use_但没有_tool_use_块时发一条无名活动() {
    let evidence = translate(
        assistant()
            .with_stop("tool_use")
            .with_content(json!([{"type": "text", "text": "still working"}]))
            .build(),
    );

    assert_eq!(kinds(&evidence), ["SessionMeta", "ToolActivity"]);
    assert_eq!(
        evidence[1].kind,
        EvidenceKind::ToolActivity {
            tool: None,
            message: Some("still working".to_string()),
        }
    );
}

#[test]
fn stop_reason_缺失且没有_tool_use_块同样发无名活动() {
    let evidence = translate(
        assistant()
            .with_content(json!([{"type": "text", "text": "partial"}]))
            .build(),
    );

    assert_eq!(kinds(&evidence), ["SessionMeta", "ToolActivity"]);
    match &evidence[1].kind {
        EvidenceKind::ToolActivity { tool, .. } => assert_eq!(*tool, None),
        other => panic!("期望 ToolActivity，收到 {other:?}"),
    }
}

#[test]
fn 记录里最后一段文本挂在第一条_tool_activity_上_其余不带() {
    let evidence = translate(
        assistant()
            .with_stop("tool_use")
            .with_content(json!([
                {"type": "text", "text": "first"},
                {"type": "tool_use", "name": "Read"},
                {"type": "text", "text": "editing now"},
                {"type": "tool_use", "name": "Edit"},
            ]))
            .build(),
    );

    let tools: Vec<_> = evidence
        .iter()
        .filter_map(|e| match &e.kind {
            EvidenceKind::ToolActivity { tool, message } => Some((tool.clone(), message.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        tools,
        [
            (Some("Read".to_string()), Some("editing now".to_string())),
            (Some("Edit".to_string()), None),
        ]
    );
}

#[test]
fn 没有_tool_use_块时那条无名活动带记录的文本() {
    let evidence = translate(
        assistant()
            .with_stop("tool_use")
            .with_content(json!([{"type": "text", "text": "still working"}]))
            .build(),
    );

    assert_eq!(
        evidence.last().unwrap().kind,
        EvidenceKind::ToolActivity {
            tool: None,
            message: Some("still working".to_string()),
        }
    );
}

#[test]
fn assistant_记录缺_message_时只发_session_meta_不补运行中的活动() {
    let mut json = assistant().build();
    json.remove("message");

    assert_eq!(kinds(&translate(json.clone())), ["SessionMeta"]);

    // message 不是对象也一样。
    json.insert("message".to_string(), json!("oops"));
    assert_eq!(kinds(&translate(json)), ["SessionMeta"]);
}

#[test]
fn 证据顺序固定_session_meta_tokens_used_tool_activity_终态() {
    let evidence = translate(
        assistant()
            .with_stop("end_turn")
            .with_usage(json!({"input_tokens": 1, "output_tokens": 2}))
            .with_content(json!([
                {"type": "tool_use", "name": "Read"},
                {"type": "tool_use", "name": "Edit"},
                {"type": "text", "text": "finished"},
            ]))
            .build(),
    );

    assert_eq!(
        kinds(&evidence),
        [
            "SessionMeta",
            "TokensUsed",
            "ToolActivity",
            "ToolActivity",
            "TurnCompleted"
        ]
    );
}

// =================================================== token 账本的键与数

#[test]
fn m_message_id_优先_缺的用量计_0_source_是记录路径() {
    // requestId 一并摆上：两者都在时 `m:` 必须胜出，
    // 只放 message.id 的用例看不见这条优先级。
    let mut json = assistant()
        .with_stop("end_turn")
        .with_usage(json!({
            "input_tokens": 12,
            "output_tokens": 7,
            "cache_read_input_tokens": 100,
        }))
        .build();
    json.insert("requestId".to_string(), json!("req-7"));

    let evidence = translate(json);

    match tokens_of(&evidence) {
        EvidenceKind::TokensUsed {
            source,
            key,
            model,
            input,
            output,
            cache_read,
            cache_write,
        } => {
            assert_eq!(key, "m:msg-1");
            assert_eq!(source, MAIN_PATH);
            assert_eq!(model, "claude-opus-5");
            assert_eq!(
                (*input, *output, *cache_read, *cache_write),
                (12, 7, 100, 0)
            );
        }
        other => panic!("期望 TokensUsed，收到 {other:?}"),
    }
}

#[test]
fn 同一_message_id_的两条流式记录给出同键同数() {
    let usage = json!({"input_tokens": 12, "output_tokens": 7});
    let first = translate_at(
        assistant()
            .with_stop("tool_use")
            .with_usage(usage.clone())
            .build(),
        MAIN_PATH,
        0,
    );
    let second = translate_at(
        assistant().with_stop("end_turn").with_usage(usage).build(),
        MAIN_PATH,
        512,
    );

    assert_eq!(tokens_of(&first), tokens_of(&second));
}

#[test]
fn 缺_message_id_退到_r_request_id() {
    let mut json = assistant()
        .with_stop("end_turn")
        .with_usage(json!({"input_tokens": 1}))
        .without_message_id()
        .build();
    json.insert("requestId".to_string(), json!("req-7"));

    assert_eq!(usage_key_of(&translate(json)), "r:req-7");
}

#[test]
fn message_id_与_request_id_都缺退到_n_行偏移() {
    let evidence = translate_at(
        assistant()
            .with_stop("end_turn")
            .with_usage(json!({"input_tokens": 1}))
            .without_message_id()
            .build(),
        MAIN_PATH,
        4096,
    );

    // 账本身份是 (vendor, key)，没有全局 id 的兜底键必须带路径才不跨文件相撞。
    assert_eq!(usage_key_of(&evidence), format!("n:{MAIN_PATH}:4096"));
}

#[test]
fn synthetic_不发_tokens_used_只发_session_meta_且是旁支() {
    let evidence = translate(
        assistant()
            .with_model("<synthetic>")
            .with_stop("end_turn")
            .with_usage(json!({"input_tokens": 9, "output_tokens": 9}))
            .with_content(json!([{"type": "text", "text": "api error"}]))
            .build(),
    );

    assert_eq!(kinds(&evidence), ["SessionMeta"]);
    assert!(evidence[0].is_sidechain);
    // synthetic 不是真用过的模型，不进 SessionMeta。
    assert_eq!(meta_of(&evidence).2, None);
}

#[test]
fn synthetic_没有_cwd_entrypoint_时仍发一条空的_session_meta_刷新活动时间() {
    let mut json = assistant()
        .with_model("<synthetic>")
        .with_stop("end_turn")
        .with_content(json!([{"type": "text", "text": "api error"}]))
        .build();
    json.remove("cwd");
    json.remove("entrypoint");

    assert_eq!(
        described(&translate(json)),
        ["meta(title:null,workspace:null,entrypoint:null,model:null,side:true)"]
    );
}

// ================================================== isSidechain 五条规则

#[test]
fn 记录自报_is_sidechain() {
    let mut json = user(json!("go"));
    json.insert("isSidechain".to_string(), json!(true));

    assert!(translate(json).iter().all(|e| e.is_sidechain));
}

#[test]
fn 记录带_agent_id() {
    let mut json = user(json!("go"));
    json.insert("agentId".to_string(), json!("agent-7b8c9d"));

    assert!(translate(json).iter().all(|e| e.is_sidechain));
}

#[test]
fn 记录带_parent_session_id() {
    let mut json = user(json!("go"));
    json.insert("parentSessionId".to_string(), json!("s-parent"));

    assert!(translate(json).iter().all(|e| e.is_sidechain));
}

#[test]
fn 路径含_subagents() {
    let evidence = translate_at(
        user(json!("go")),
        "/projects/-work-repo/s-1/subagents/x.jsonl",
        0,
    );

    assert!(evidence.iter().all(|e| e.is_sidechain));
}

#[test]
fn 文件名以_agent_开头() {
    let evidence = translate_at(
        user(json!("go")),
        "/projects/-work-repo/agent-7b8c9d.jsonl",
        0,
    );

    assert!(evidence.iter().all(|e| e.is_sidechain));
}

#[test]
fn 都不成立时不是旁支() {
    assert!(translate(user(json!("go"))).iter().all(|e| !e.is_sidechain));
}

#[test]
fn 显式_null_的_agent_id_不算旁支() {
    // 缺键与显式 null 是一回事。
    let mut json = user(json!("go"));
    json.insert("agentId".to_string(), Value::Null);
    json.insert("parentSessionId".to_string(), Value::Null);

    assert!(translate(json).iter().all(|e| !e.is_sidechain));
}

// ============================================================ 丢弃与兜底

#[test]
fn session_id_缺失时退到文件名主干() {
    let mut json = user(json!("go"));
    json.remove("sessionId");

    let evidence = translate_at(json, "/projects/-work-repo/s-9.jsonl", 0);

    assert!(evidence.iter().all(|e| e.session_id == "s-9"));
}

#[test]
fn 没有_timestamp_的记录返回空() {
    let mut json = user(json!("go"));
    json.remove("timestamp");

    assert!(translate(json).is_empty());
}

#[test]
fn timestamp_解析失败的记录返回空() {
    let mut json = user(json!("go"));
    json.insert("timestamp".to_string(), json!("not a date"));

    assert!(translate(json).is_empty());
}

#[test]
fn 非_user_assistant_类型返回空() {
    assert!(
        translate(object(
            json!({"type": "summary", "summary": "x", "timestamp": TS})
        ))
        .is_empty()
    );
    assert!(
        translate(object(
            json!({"type": "ai-title", "timestamp": TS, "cwd": "/work/repo"})
        ))
        .is_empty()
    );
}

// ================================================ ClaudeActivity 端到端

#[tokio::test]
async fn 主转录与_subagents_子文件都读到_证据顺序与偏移正确() {
    const PROJECTS: &str = "/projects";
    let files = fixture_files(PROJECTS);
    assert_eq!(files.len(), 2, "夹具应有主转录与一份 subagents 子转录");

    let mut builder = FakePlatform::builder();
    for (path, contents) in &files {
        builder = builder.file(path.clone(), contents.clone());
    }
    let fake = Arc::new(builder.build());
    let activity = ClaudeActivity::new(fake.clone(), PROJECTS);

    assert_eq!(activity.watched_directories(), [PROJECTS.to_string()]);

    let lookup = |_: &str| -> Option<ReadOffset> { None };
    let batch: ActivityBatch = activity
        .collect(fake.now() + TimeDelta::hours(1), &lookup)
        .await
        .unwrap();

    const SESSION: &str = "9f3c1d20-0a11-4b22-8c33-d44e55f66a77";
    let main_file = format!("{PROJECTS}/-work-repo/{SESSION}.jsonl");
    let sub_file = format!("{PROJECTS}/-work-repo/{SESSION}/subagents/agent-7b8c9d.jsonl");

    assert_eq!(
        batch.offsets.keys().cloned().collect::<Vec<_>>(),
        [main_file.clone(), sub_file.clone()]
    );
    assert_eq!(
        batch.offsets[&main_file].bytes,
        files.iter().find(|(p, _)| *p == main_file).unwrap().1.len() as u64
    );
    assert_eq!(
        batch.offsets[&sub_file].bytes,
        files.iter().find(|(p, _)| *p == sub_file).unwrap().1.len() as u64
    );
    assert!(batch.reset_sources.is_empty());

    assert_eq!(
        described(&batch.evidence),
        [
            // 主转录：summary 行不产证据；prompt 开回合；工具轮；工具结果只刷新会话；完成。
            "meta(title:tidy the parser,workspace:/work/repo,entrypoint:cli,model:null,side:false)",
            "started(aa000001-0000-4000-8000-000000000001,side:false)",
            "meta(title:null,workspace:/work/repo,entrypoint:cli,model:claude-opus-5,side:false)",
            "tokens(m:msg-0001,claude-opus-5,12/7/100/8,side:false)",
            "tool(Read,side:false)",
            "meta(title:null,workspace:/work/repo,entrypoint:cli,model:null,side:false)",
            "meta(title:null,workspace:/work/repo,entrypoint:cli,model:claude-opus-5,side:false)",
            "tokens(m:msg-0002,claude-opus-5,20/9/0/0,side:false)",
            "completed(all set,side:false)",
            // 子 agent 转录：记录自带父会话 id，整段都是旁支。
            "meta(title:list the files,workspace:/work/repo,entrypoint:cli,model:null,side:true)",
            "started(bb000001-0000-4000-8000-000000000001,side:true)",
            "meta(title:null,workspace:/work/repo,entrypoint:cli,model:claude-haiku-4-5,side:true)",
            "tokens(m:msg-0003,claude-haiku-4-5,5/3/0/0,side:true)",
            "completed(three files,side:true)",
        ]
    );

    // 子 agent 的记录带的是父会话 id，来源却是自己的文件：撤回以文件为单位。
    assert!(batch.evidence.iter().all(|e| e.session_id == SESSION));
    assert_eq!(
        batch
            .evidence
            .iter()
            .filter_map(|e| match &e.kind {
                EvidenceKind::TokensUsed { source, .. } => Some(source.clone()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        [main_file.clone(), main_file, sub_file]
    );
}

/// 把 `fixtures/claude/transcripts/` 下的夹具映射成「假文件系统路径 → 内容」，
/// 目录结构原样挂到 `projects` 下面。
fn fixture_files(projects: &str) -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/claude/transcripts");
    let mut files = Vec::new();
    walk(&root, &root, projects, &mut files);
    files.sort();
    files
}

fn walk(root: &Path, directory: &Path, projects: &str, files: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(directory).expect("读得到转录夹具目录") {
        let path = entry.expect("读得到目录项").path();
        if path.is_dir() {
            walk(root, &path, projects, files);
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .expect("夹具都在 root 下")
            .to_string_lossy()
            .replace('\\', "/");
        files.push((
            format!("{projects}/{relative}"),
            std::fs::read_to_string(&path).expect("读得到转录夹具"),
        ));
    }
}

// Assistant 的具名参数。

impl Assistant {
    fn with_content(mut self, content: Value) -> Self {
        self.content = Some(content);
        self
    }

    fn with_stop(mut self, stop: &'static str) -> Self {
        self.stop = Some(stop);
        self
    }

    fn with_usage(mut self, usage: Value) -> Self {
        self.usage = Some(usage);
        self
    }

    fn with_model(mut self, model: &'static str) -> Self {
        self.model = Some(model);
        self
    }

    fn without_message_id(mut self) -> Self {
        self.message_id = None;
        self
    }
}
