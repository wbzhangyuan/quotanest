//! `CodexTranslator` 与 `CodexActivity` 的用例。
//!
//! 规格是 `docs/07-codex-activity.md` 加本机实测（`~/.codex/sessions/` 下 612 个文件）。
//!
//! 端到端那几条读的是 `fixtures/codex/sessions/`，一个字节都没改。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_collector::agents::codex::activity::{CodexActivity, CodexTranslator};
use quotanest_collector::agents::codex::adapter::CodexAdapter;
use quotanest_collector::recipes::JsonlRecord;
use quotanest_core::domain::{Evidence, EvidenceKind, Installation};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, AgentAdapter, Platform, PlatformFileSystem, ReadOffset,
};
use quotanest_core::testing::FakePlatform;
use serde_json::{Map, Value, json};

mod common;
use common::object;

/// 假文件系统里挂夹具的位置，镜像真实布局。
const SESSIONS: &str = "/home/test/.codex/sessions";

/// 单元用例里那个文件的路径，主干末尾是一个合法 uuid。
const PATH: &str = "/home/test/.codex/sessions/2026/09/19/rollout-2026-09-19T03-00-00-01a09597-a654-73d2-9e76-ed171620de16.jsonl";

/// [`PATH`] 里那个会话 id。
const SESSION: &str = "01a09597-a654-73d2-9e76-ed171620de16";

const TS: &str = "2026-09-19T03:00:00.000Z";

/// 记录里的那一刻，[`TS`] 解析出来的值。
fn at() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 3, 0, 0)
}

/// 本轮采集的时间。
fn now() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 6, 0, 0)
}

/// 一条顶层记录：`{timestamp, ordinal, type, payload}`。
fn top(record_type: &str, ordinal: u64, payload: Value) -> Map<String, Value> {
    object(json!({
        "timestamp": TS,
        "ordinal": ordinal,
        "type": record_type,
        "payload": payload,
    }))
}

/// 一条 `event_msg`：二级判别写在 `payload.type` 里。
fn event(ordinal: u64, mut payload: Value, event_type: &str) -> Map<String, Value> {
    payload
        .as_object_mut()
        .expect("payload 是对象")
        .insert("type".to_string(), json!(event_type));
    top("event_msg", ordinal, payload)
}

/// 一条 `event_msg/item_completed`。
fn item(turn_id: &str, item: Value) -> Map<String, Value> {
    event(
        1,
        json!({"turn_id": turn_id, "item": item}),
        "item_completed",
    )
}

fn record(json: Map<String, Value>, line_offset: u64) -> JsonlRecord {
    JsonlRecord {
        path: PATH.to_string(),
        json,
        line_offset,
        now: now(),
    }
}

/// 一个只用一次的翻译器：每文件状态从零开始。
fn translate(json: Map<String, Value>) -> Vec<Evidence> {
    CodexTranslator::new().translate(&record(json, 0))
}

/// 已经见过 `turn_context` 的翻译器：[`PATH`] 那个文件的模型名是 `gpt-5.6-sol`。
///
/// token 用例几乎都要它——模型名取不到就不发 `TokensUsed`，没有这一步全是空表。
/// 它占掉行偏移 0，所以后续记录一律给非 0 偏移，免得把状态复位掉。
fn with_model() -> CodexTranslator {
    let translator = CodexTranslator::new();
    translator.translate(&record(
        top("turn_context", 1, json!({"model": "gpt-5.6-sol"})),
        0,
    ));
    translator
}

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

/// 把证据压成一行好断言的描述，顺序与字段一起比。
///
/// `ToolActivity` 连 `message` 一起打：隐私边界就落在这个字段上，不打等于不看。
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
        EvidenceKind::ToolActivity { tool, message } => {
            format!("tool({},msg:{},side:{side})", text(tool), text(message))
        }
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

/// 唯一那条证据。
fn only(evidence: &[Evidence]) -> &Evidence {
    assert_eq!(evidence.len(), 1, "期望恰好一条证据，收到 {evidence:?}");
    &evidence[0]
}

// ============================================================== 会话事实

#[test]
fn session_meta_给工作区与入口_模型不进这一条() {
    // `payload.cwd` 原样给完整路径，core 只留末段；`entrypoint` 取 `originator`。
    // `base_instructions.provenance.model` 只做账本的模型兜底，不当会话展示的模型：
    // 它是「这份基础指令是给哪个模型写的」，与这一回合实际跑的模型不一定是同一个。
    let evidence = translate(top(
        "session_meta",
        1,
        json!({
            "session_id": SESSION,
            "cwd": "/work/repo",
            "originator": "codex_cli_rs",
            "cli_version": "0.155.0",
            "base_instructions": {"provenance": {"model": "gpt-5.6-base"}},
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "meta(title:null,workspace:/work/repo,entrypoint:codex_cli_rs,model:null,side:false)"
    );
    assert_eq!(evidence[0].session_id, SESSION);
    assert_eq!(evidence[0].at, at());
}

#[test]
fn session_meta_没有_cwd_也没有_originator_时不发() {
    // 四个字段全空的 SessionMeta 只会让状态机空转一遍。
    let evidence = translate(top("session_meta", 1, json!({"session_id": SESSION})));

    assert!(evidence.is_empty(), "收到 {evidence:?}");
}

#[test]
fn turn_context_给模型() {
    let evidence = translate(top(
        "turn_context",
        2,
        json!({"turn_id": "t-1", "cwd": "/work/repo", "model": "gpt-5.6-sol"}),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "meta(title:null,workspace:null,entrypoint:null,model:gpt-5.6-sol,side:false)"
    );
}

#[test]
fn thread_settings_applied_同样给模型() {
    let evidence = translate(event(
        2,
        json!({"thread_settings": {"model": "gpt-5.6-sol", "effort": "high"}}),
        "thread_settings_applied",
    ));

    assert_eq!(
        describe(only(&evidence)),
        "meta(title:null,workspace:null,entrypoint:null,model:gpt-5.6-sol,side:false)"
    );
}

#[test]
fn turn_context_缺模型时不发() {
    let evidence = translate(top("turn_context", 2, json!({"turn_id": "t-1"})));

    assert!(evidence.is_empty(), "收到 {evidence:?}");
}

// ====================================================== 两种 type 的大小写

#[test]
fn user_message_的内容元素是小写_text_取来当标题() {
    // 实测：`UserMessage` 的内容元素写的是 `{"type":"text",...}`（小写），
    // 本机 560 条无一例外。
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "UserMessage",
            "id": "item-0001",
            "content": [{"type": "text", "text": " tidy the parser ", "text_elements": []}],
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "meta(title:tidy the parser,workspace:null,entrypoint:null,model:null,side:false)"
    );
}

#[test]
fn agent_message_的内容元素是大写_text_取来当可见文本() {
    // 实测：`AgentMessage` 的内容元素写的是 `{"type":"Text",...}`（大写 T），
    // 本机 7594 条无一例外。与上一条的小写是 Codex 格式自身的不一致，
    // 照一种写就会漏掉另一种。
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "AgentMessage",
            "id": "msg-0001",
            "content": [{"type": "Text", "text": "parser tidied"}],
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(null,msg:parser tidied,side:false)"
    );
}

#[test]
fn 内容元素的_type_大小写不敏感_两种写法都取得到() {
    // 把两种大小写交叉过来：只认其中一种的实现会在这里漏掉文本。
    let user = translate(item(
        "t-1",
        json!({
            "type": "UserMessage",
            "content": [{"type": "Text", "text": "upper in user"}],
        }),
    ));
    let agent = translate(item(
        "t-1",
        json!({
            "type": "AgentMessage",
            "content": [{"type": "text", "text": "lower in agent"}],
        }),
    ));

    assert_eq!(
        describe(only(&user)),
        "meta(title:upper in user,workspace:null,entrypoint:null,model:null,side:false)"
    );
    assert_eq!(
        describe(only(&agent)),
        "tool(null,msg:lower in agent,side:false)"
    );
}

#[test]
fn 多段文本换行拼接_空段与非文本元素跳过() {
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "UserMessage",
            "content": [
                {"type": "text", "text": "first"},
                {"type": "image", "path": "/work/repo/shot.png"},
                {"type": "text", "text": "  "},
                {"type": "text", "text": "second"},
            ],
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "meta(title:first\nsecond,workspace:null,entrypoint:null,model:null,side:false)"
    );
}

#[test]
fn user_message_没有文本时不发() {
    let evidence = translate(item("t-1", json!({"type": "UserMessage", "content": []})));

    assert!(evidence.is_empty(), "收到 {evidence:?}");
}

// ============================================================ 工具与隐私

#[test]
fn command_execution_只给工具名_输入输出一个字都不进证据() {
    // 隐私靠模型不靠过滤：`ToolActivity.message` 是会流进报告的可见文本字段，
    // 命令、工作目录与标准输出塞进去等于绕过这条规则。
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "CommandExecution",
            "id": "exec-0001",
            "command": ["bash", "-lc", "cat /work/repo/secret.env"],
            "cwd": "file:///work/repo",
            "status": "completed",
            "exit_code": 0,
            "stdout": "TOKEN=should-never-reach-the-report\n",
            "stderr": "boom",
            "aggregated_output": "TOKEN=should-never-reach-the-report\n",
            "formatted_output": "TOKEN=should-never-reach-the-report\n",
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(CommandExecution,msg:null,side:false)"
    );
    assert_no_secrets(&evidence);
}

#[test]
fn file_change_与_image_view_不带完整路径() {
    let changes = translate(item(
        "t-1",
        json!({
            "type": "FileChange",
            "changes": [{"path": "/work/repo/secret.env", "kind": "modify"}],
            "status": "completed",
            "stdout": "TOKEN=should-never-reach-the-report",
        }),
    ));
    let image = translate(item(
        "t-1",
        json!({"type": "ImageView", "path": "/work/repo/secret.env"}),
    ));

    assert_eq!(
        describe(only(&changes)),
        "tool(FileChange,msg:null,side:false)"
    );
    assert_eq!(
        describe(only(&image)),
        "tool(ImageView,msg:null,side:false)"
    );
    assert_no_secrets(&changes);
    assert_no_secrets(&image);
}

#[test]
fn web_search_与_extension_的_query_不进证据() {
    // query 是用户输入的原文。
    let search = translate(item(
        "t-1",
        json!({"type": "WebSearch", "query": "TOKEN=should-never-reach-the-report"}),
    ));
    let extension = translate(item(
        "t-1",
        json!({"type": "Extension", "kind": "search", "query": "/work/repo/secret.env"}),
    ));

    assert_eq!(
        describe(only(&search)),
        "tool(WebSearch,msg:null,side:false)"
    );
    assert_eq!(
        describe(only(&extension)),
        "tool(Extension,msg:null,side:false)"
    );
    assert_no_secrets(&search);
    assert_no_secrets(&extension);
}

#[test]
fn reasoning_的推理正文不进证据() {
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "Reasoning",
            "summary_text": "TOKEN=should-never-reach-the-report",
            "raw_content": "/work/repo/secret.env",
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(Reasoning,msg:null,side:false)"
    );
    assert_no_secrets(&evidence);
}

#[test]
fn mcp_tool_call_的工具名更具体_参数与结果不进证据() {
    let evidence = translate(item(
        "t-1",
        json!({
            "type": "McpToolCall",
            "server": "docs",
            "tool": "searchDocuments",
            "arguments": "{\"q\":\"TOKEN=should-never-reach-the-report\"}",
            "result": "/work/repo/secret.env",
            "status": "completed",
        }),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(searchDocuments,msg:null,side:false)"
    );
    assert_no_secrets(&evidence);
}

#[test]
fn mcp_tool_call_缺工具名时退到_item_type() {
    let evidence = translate(item(
        "t-1",
        json!({"type": "McpToolCall", "server": "docs"}),
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(McpToolCall,msg:null,side:false)"
    );
}

#[test]
fn 没有_item_type_的记录不产证据() {
    let evidence = translate(item("t-1", json!({"id": "x-1"})));

    assert!(evidence.is_empty(), "收到 {evidence:?}");
}

// ================================================================ 回合

#[test]
fn task_started_开回合_turn_id_取_payload_的() {
    let evidence = translate(event(
        3,
        json!({"turn_id": "turn-1", "root_turn_id": "turn-1", "started_at": 1789779601}),
        "task_started",
    ));

    assert_eq!(describe(only(&evidence)), "started(turn-1,side:false)");
}

#[test]
fn task_started_缺_root_turn_id_按主回合处理() {
    // 实测：本机 8229 条 `task_started` 里带 `root_turn_id` 的是少数（近 60 个文件里 34/568）。
    // 把「没有」当成「与 turn_id 不等」会把几乎所有回合判成子回合，
    // 报告里一个运行中的回合都不会有。
    let evidence = translate(event(
        3,
        json!({"turn_id": "turn-1", "started_at": 1789779601}),
        "task_started",
    ));

    assert_eq!(describe(only(&evidence)), "started(turn-1,side:false)");
}

#[test]
fn task_started_缺_turn_id_时退到_t_加时刻的微秒_epoch() {
    // 兜底 turnId 写成 `t` 加微秒 epoch 整数，**不走面向人的格式化**：turnId 会进 core 那边
    // 的去重键，身份标识不该依赖「时间怎么打印」；`t` 前缀标明兜底 id，它不是 UUID 形状，键里保留会话 id。
    // 顺带钉住时区换算：+08:00 的输入必须按同一瞬间算 epoch。
    let mut json = event(3, json!({"started_at": 1789779601}), "task_started");
    json.insert(
        "timestamp".to_string(),
        json!("2026-09-19T11:00:00.583134+08:00"),
    );

    let evidence = translate(json);

    assert_eq!(
        evidence[0].kind,
        EvidenceKind::TurnStarted {
            // 2026-09-19T03:00:00.583134Z 的微秒 epoch。
            turn_id: "t1789786800583134".to_string()
        }
    );
}

#[test]
fn task_complete_带最后一条可见回复() {
    let evidence = translate(event(
        9,
        json!({"turn_id": "turn-1", "last_agent_message": "parser tidied"}),
        "task_complete",
    ));

    assert_eq!(
        describe(only(&evidence)),
        "completed(parser tidied,side:false)"
    );
}

#[test]
fn turn_aborted_不带消息() {
    // 中断不带文本，状态机保留此前看到的那一段。
    let evidence = translate(event(
        7,
        json!({"turn_id": "turn-1", "reason": "interrupted"}),
        "turn_aborted",
    ));

    assert_eq!(describe(only(&evidence)), "interrupted(side:false)");
}

// ============================================================== 子回合

#[test]
fn 子回合的_task_started_不开新回合_只刷新活动时间() {
    let translator = CodexTranslator::new();

    let evidence = translator.translate(&record(
        event(
            3,
            json!({"turn_id": "sub-1", "root_turn_id": "turn-1"}),
            "task_started",
        ),
        0,
    ));

    assert_eq!(kinds(&evidence), ["ToolActivity"], "子回合不许开新回合");
    assert_eq!(describe(only(&evidence)), "tool(null,msg:null,side:true)");
}

#[test]
fn 子回合的_task_complete_与_turn_aborted_靠记下的_id_认出来() {
    // 实测：`task_complete` 与 `turn_aborted` **不带** `root_turn_id`
    //（本机 8113 条 task_complete、110 条 turn_aborted 带它的都是 0 条），只能靠 task_started 时记下的
    // 子回合 id 认。不记就会把子 agent 的收尾当成主回合答完。
    let translator = CodexTranslator::new();
    translator.translate(&record(
        event(
            3,
            json!({"turn_id": "sub-1", "root_turn_id": "turn-1"}),
            "task_started",
        ),
        0,
    ));

    let completed = translator.translate(&record(
        event(
            6,
            json!({"turn_id": "sub-1", "last_agent_message": "helper done"}),
            "task_complete",
        ),
        100,
    ));
    let aborted = translator.translate(&record(
        event(7, json!({"turn_id": "sub-1"}), "turn_aborted"),
        200,
    ));
    let root_completed = translator.translate(&record(
        event(
            8,
            json!({"turn_id": "turn-1", "last_agent_message": "all set"}),
            "task_complete",
        ),
        300,
    ));

    assert_eq!(describe(only(&completed)), "tool(null,msg:null,side:true)");
    assert_eq!(describe(only(&aborted)), "tool(null,msg:null,side:true)");
    assert_eq!(
        describe(only(&root_completed)),
        "completed(all set,side:false)",
        "主回合不受影响"
    );
}

#[test]
fn 子回合里的_item_completed_是旁支() {
    let translator = CodexTranslator::new();
    translator.translate(&record(
        event(
            3,
            json!({"turn_id": "sub-1", "root_turn_id": "turn-1"}),
            "task_started",
        ),
        0,
    ));

    let evidence = translator.translate(&record(
        event(
            4,
            json!({
                "turn_id": "sub-1",
                "item": {"type": "SubAgentActivity", "agent_path": "/root/helper"},
            }),
            "item_completed",
        ),
        100,
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tool(SubAgentActivity,msg:null,side:true)"
    );
}

// ============================================================== token

#[test]
fn token_usage_record_的键取_response_id_缓存部分从输入里扣掉() {
    // Codex 的 `cached_input_tokens` 是 `input_tokens` 的子集（本机 19175 个 usage
    // 对象无一例外，且 total == input + output），而账本的四个桶互斥相加。
    // 照字段名直搬会把缓存读的那部分算两遍。
    let translator = with_model();

    let evidence = translator.translate(&record(
        top(
            "token_usage_record",
            6,
            json!({
                "response_id": "resp-0001",
                "turn_id": "turn-1",
                "root_turn_id": "turn-1",
                "usage": {
                    "input_tokens": 29037,
                    "cached_input_tokens": 28288,
                    "cache_write_input_tokens": 0,
                    "output_tokens": 412,
                    "reasoning_output_tokens": 118,
                    "total_tokens": 29449,
                },
            }),
        ),
        100,
    ));

    assert_eq!(
        describe(only(&evidence)),
        "tokens(r:resp-0001,gpt-5.6-sol,749/412/28288/0,side:false)"
    );
    let EvidenceKind::TokensUsed { source, .. } = &evidence[0].kind else {
        panic!("期望 TokensUsed");
    };
    assert_eq!(source, PATH, "撤回以文件为单位，来源要记住自己从哪读的");
}

#[test]
fn token_usage_record_缺_response_id_时退到行偏移() {
    let translator = with_model();

    let evidence = translator.translate(&record(
        top(
            "token_usage_record",
            6,
            json!({"usage": {"input_tokens": 10}}),
        ),
        4096,
    ));

    assert_eq!(
        describe(only(&evidence)),
        format!("tokens(n:{PATH}:4096,gpt-5.6-sol,10/0/0/0,side:false)")
    );
}

#[test]
fn 模型名两级回退_turn_context_压过_provenance() {
    // 两种 token 记录都不带模型名。实测 602 个有 token 记录的文件里，**264 个**
    // 只有 `session_meta.base_instructions.provenance.model` 这一级，所以它是必需的。
    let usage = || {
        top(
            "token_usage_record",
            6,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 10}}),
        )
    };
    let meta = || {
        top(
            "session_meta",
            1,
            json!({
                "cwd": "/work/repo",
                "base_instructions": {"provenance": {"model": "gpt-5.6-base"}},
            }),
        )
    };

    let provenance = CodexTranslator::new();
    provenance.translate(&record(meta(), 0));
    let provenance_model = model_of(&provenance.translate(&record(usage(), 100)));

    let context = CodexTranslator::new();
    context.translate(&record(meta(), 0));
    context.translate(&record(
        top("turn_context", 2, json!({"model": "gpt-5.6-sol"})),
        100,
    ));
    let context_model = model_of(&context.translate(&record(usage(), 200)));

    assert_eq!(provenance_model, "gpt-5.6-base");
    assert_eq!(
        context_model, "gpt-5.6-sol",
        "实际跑的模型压过基础指令的出处"
    );
}

#[test]
fn 两级模型来源都没有时不发_tokens_used() {
    // 裁定（docs/07「`TokensUsed.model` 从哪来」）：模型名取不到就跳过这条用量，
    // 不记进一个叫 unknown 的桶。代价实测为零——两级来源都没有的 88 个文件
    // token 量合计就是 0；与 Claude 那家「usage 与 model 都有才发」也一致。
    let record_usage = CodexTranslator::new().translate(&record(
        top(
            "token_usage_record",
            6,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 100}}),
        ),
        0,
    ));
    let count_usage = CodexTranslator::new().translate(&record(
        event(
            4,
            json!({"info": {"last_token_usage": {"input_tokens": 60}}}),
            "token_count",
        ),
        0,
    ));

    assert!(record_usage.is_empty(), "收到 {record_usage:?}");
    assert!(count_usage.is_empty(), "收到 {count_usage:?}");
}

#[test]
fn 模型名缺失不影响别的证据() {
    // 「不发 TokensUsed」只砍这一条证据，回合生命周期照走。
    let evidence = translate(event(
        3,
        json!({"turn_id": "turn-1", "root_turn_id": "turn-1"}),
        "task_started",
    ));

    assert_eq!(describe(only(&evidence)), "started(turn-1,side:false)");
}

#[test]
fn 后到的_provenance_压不过已经看到的_turn_context() {
    // provenance 是「这份基础指令是给哪个模型写的」，只在没有真实模型名时兜底。
    // 真机里 session_meta 恒在第一行，这条守的是它万一不在第一行时别把真模型盖掉。
    let translator = CodexTranslator::new();
    translator.translate(&record(
        top("turn_context", 1, json!({"model": "gpt-5.6-sol"})),
        0,
    ));
    translator.translate(&record(
        top(
            "session_meta",
            2,
            json!({
                "cwd": "/work/repo",
                "base_instructions": {"provenance": {"model": "gpt-5.6-base"}},
            }),
        ),
        100,
    ));

    let evidence = translator.translate(&record(
        top(
            "token_usage_record",
            3,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 10}}),
        ),
        200,
    ));

    assert_eq!(model_of(&evidence), "gpt-5.6-sol");
}

#[test]
fn 旧版的_token_count_取增量_键用_ordinal() {
    // 增量是 `info.last_token_usage`，不是累计的 `total_token_usage`。
    let translator = with_model();

    let evidence = translator.translate(&record(
        event(
            4,
            json!({
                "info": {
                    "total_token_usage": {"input_tokens": 260, "cached_input_tokens": 15, "output_tokens": 55},
                    "last_token_usage": {
                        "input_tokens": 60,
                        "cached_input_tokens": 5,
                        "cache_write_input_tokens": 0,
                        "output_tokens": 15,
                    },
                },
                "rate_limits": null,
            }),
            "token_count",
        ),
        100,
    ));

    assert_eq!(
        describe(only(&evidence)),
        format!("tokens(c:{PATH}:4,gpt-5.6-sol,55/15/5/0,side:false)")
    );
}

#[test]
fn token_count_缺_ordinal_时退到行偏移() {
    let mut json = event(
        4,
        json!({"info": {"last_token_usage": {"input_tokens": 60}}}),
        "token_count",
    );
    json.remove("ordinal");
    let translator = with_model();

    let evidence = translator.translate(&record(json, 8192));

    assert_eq!(
        describe(only(&evidence)),
        format!("tokens(n:{PATH}:8192,gpt-5.6-sol,60/0/0/0,side:false)")
    );
}

#[test]
fn 同一文件里见过_token_usage_record_之后_token_count_不再发() {
    let translator = with_model();
    translator.translate(&record(
        top(
            "token_usage_record",
            6,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 100}}),
        ),
        100,
    ));

    let evidence = translator.translate(&record(
        event(
            7,
            json!({"info": {"last_token_usage": {"input_tokens": 100}}}),
            "token_count",
        ),
        200,
    ));

    assert!(evidence.is_empty(), "同一次响应记两遍就翻倍：{evidence:?}");
}

#[test]
fn 别的文件的_token_count_不受影响() {
    // 版本判定按文件，不按翻译器。
    const OTHER: &str = "/home/test/.codex/sessions/2026/09/19/rollout-2026-09-19T04-00-00-01a04766-8042-7101-816a-c5d098517d0e.jsonl";
    let translator = with_model();
    translator.translate(&record(
        top(
            "token_usage_record",
            6,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 100}}),
        ),
        100,
    ));
    // 另一个文件的模型名也要自己给：状态按文件分，不共享。
    translator.translate(&JsonlRecord {
        path: OTHER.to_string(),
        json: top("turn_context", 1, json!({"model": "gpt-5.6-sol"})),
        line_offset: 0,
        now: now(),
    });

    let evidence = translator.translate(&JsonlRecord {
        path: OTHER.to_string(),
        json: event(
            3,
            json!({"info": {"last_token_usage": {"input_tokens": 60}}}),
            "token_count",
        ),
        line_offset: 100,
        now: now(),
    });

    assert_eq!(kinds(&evidence), ["TokensUsed"]);
}

#[test]
fn 文件被从头重读时每文件状态复位() {
    // 重写判定命中后配方从 0 重读。状态不复位的话：前半截的 token_count 会被
    // 上一轮留下的「新版」标记错误忽略，子回合 id 也会留着不该留的。
    let translator = CodexTranslator::new();
    translator.translate(&record(
        top(
            "token_usage_record",
            6,
            json!({"response_id": "resp-0001", "usage": {"input_tokens": 100}}),
        ),
        512,
    ));

    // 行偏移 0 只可能来自「从文件头读」。真机里第一行恒是 session_meta，
    // 模型名跟着它的 provenance 一起回来。
    translator.translate(&record(
        top(
            "session_meta",
            1,
            json!({
                "cwd": "/work/repo",
                "base_instructions": {"provenance": {"model": "gpt-5.6-sol"}},
            }),
        ),
        0,
    ));
    let evidence = translator.translate(&record(
        event(
            2,
            json!({"info": {"last_token_usage": {"input_tokens": 60}}}),
            "token_count",
        ),
        100,
    ));

    assert_eq!(kinds(&evidence), ["TokensUsed"], "复位之后回退路径该恢复");
}

// ============================================================== 认不出的记录

#[test]
fn 没有_timestamp_或解析不了的记录返回空() {
    let mut missing = top("session_meta", 1, json!({"cwd": "/work/repo"}));
    missing.remove("timestamp");
    let mut broken = top("session_meta", 1, json!({"cwd": "/work/repo"}));
    broken.insert("timestamp".to_string(), json!("not a time"));

    assert!(translate(missing).is_empty());
    assert!(translate(broken).is_empty());
}

#[test]
fn 不认识的顶层类型与二级类型返回空() {
    assert!(translate(top("response_item", 5, json!({"role": "assistant"}))).is_empty());
    assert!(translate(top("compacted", 5, json!({}))).is_empty());
    assert!(translate(event(5, json!({}), "agent_reasoning_delta")).is_empty());
}

#[test]
fn payload_不是对象的记录返回空() {
    let mut json = top("session_meta", 1, json!({}));
    json.insert("payload".to_string(), json!("oops"));

    assert!(translate(json).is_empty());
}

// ====================================================== CodexActivity 端到端

/// 夹具一：现代完整生命周期，`token_count` 与 `token_usage_record` 同时存在，
/// 且 `token_count` **排在前面**。
const MODERN: &str =
    "2026/09/19/rollout-2026-09-19T03-00-00-01a09597-a654-73d2-9e76-ed171620de16.jsonl";

/// 夹具二：旧版，只有 `token_count`。
const LEGACY: &str =
    "2026/09/19/rollout-2026-09-19T04-00-00-01a04766-8042-7101-816a-c5d098517d0e.jsonl";

/// 夹具三：中断 + 子回合。
const SUBTURN: &str =
    "2026/09/19/rollout-2026-09-19T05-00-00-01a09a10-7af9-7332-91d9-712b87ff1e25.jsonl";

#[tokio::test]
async fn 夹具一_现代文件_token_count_排在前面也不许重复计数() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;
    let evidence = from(&batch, MODERN);

    assert_eq!(
        described(&evidence),
        [
            "meta(title:null,workspace:/work/repo,entrypoint:codex_cli_rs,model:null,side:false)",
            "meta(title:null,workspace:null,entrypoint:null,model:gpt-5.6-sol,side:false)",
            "started(01a09597-1b3c-7401-a8d7-000000000001,side:false)",
            "meta(title:tidy the parser,workspace:null,entrypoint:null,model:null,side:false)",
            // 第 5 行那条 token_count 在这里：它排在 token_usage_record 前面，
            // 翻译阶段看不出这个文件是新版，批次翻完才撤得掉。
            "tokens(r:resp-0001,gpt-5.6-sol,80/30/20/5,side:false)",
            "tool(CommandExecution,msg:null,side:false)",
            "tool(null,msg:parser tidied,side:false)",
            "completed(parser tidied,side:false)",
        ]
    );
    let keys = token_keys(&evidence);
    assert_eq!(keys, ["r:resp-0001"], "c: 那条必须被撤掉");
}

#[tokio::test]
async fn 夹具一_命令输出一个字都不出现在证据里() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;

    assert_no_secrets(&batch.evidence);
}

#[tokio::test]
async fn 夹具二_旧版只有_token_count_按_ordinal_逐条记账() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;
    let evidence = from(&batch, LEGACY);

    assert_eq!(
        described(&evidence),
        [
            "meta(title:null,workspace:/work/repo,entrypoint:codex_cli_rs,model:null,side:false)",
            "started(01a04766-1b3c-7401-a8d7-000000000002,side:false)",
            // 模型名没有 turn_context 可取，退到 session_meta 的 provenance。
            format!("tokens(c:{SESSIONS}/{LEGACY}:3,gpt-5.6-sol,190/40/10/0,side:false)").as_str(),
            format!("tokens(c:{SESSIONS}/{LEGACY}:4,gpt-5.6-sol,55/15/5/0,side:false)").as_str(),
            "completed(done,side:false)",
        ]
    );
}

#[tokio::test]
async fn 夹具三_子回合不开新回合_但_token_照样记账() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;
    let evidence = from(&batch, SUBTURN);

    assert_eq!(
        described(&evidence),
        [
            "meta(title:null,workspace:/work/repo,entrypoint:codex_cli_rs,model:null,side:false)",
            "started(01a09a10-1b3c-7401-a8d7-000000000003,side:false)",
            // 子回合的 task_started / task_complete 都只刷新活动时间。
            "tool(null,msg:null,side:true)",
            "tool(SubAgentActivity,msg:null,side:true)",
            "tokens(r:resp-0002,gpt-5.6-sol,62/12/8/0,side:true)",
            "tool(null,msg:null,side:true)",
            "interrupted(side:false)",
        ]
    );
    assert_eq!(
        kinds(&evidence)
            .iter()
            .filter(|kind| **kind == "TurnStarted")
            .count(),
        1,
        "一次多 agent 会话只该有一个回合"
    );
    assert_eq!(
        token_keys(&evidence),
        ["r:resp-0002"],
        "子 agent 花的额度一样算数"
    );
}

#[tokio::test]
async fn 只收_rollout_开头的_jsonl_别的文件不读() {
    let (activity, fake) = mounted_with(&[
        (
            "/home/test/.codex/sessions/2026/09/19/notes.jsonl",
            "{\"timestamp\":\"2026-09-19T03:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/elsewhere\"}}\n",
        ),
        ("/home/test/.codex/sessions/history.json", "{}\n"),
    ]);

    let batch = collect(&activity, &fake).await;

    assert_eq!(
        batch.offsets.len(),
        3,
        "只该读三份夹具：{:?}",
        batch.offsets.keys().collect::<Vec<_>>()
    );
    assert!(
        batch
            .evidence
            .iter()
            .all(|evidence| !describe(evidence).contains("/elsewhere")),
        "非 rollout 文件不该被读"
    );
}

#[tokio::test]
async fn 会话_id_取文件名里的_uuid_段() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;

    let evidence = from(&batch, MODERN);
    let ids: Vec<&str> = evidence
        .iter()
        .map(|evidence| evidence.session_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(ids, [SESSION], "一个文件里每条记录都是同一个会话");
}

#[tokio::test]
async fn 会话_id_切点落在多字节字符中间时不_panic_退到整个主干() {
    // "rollout-" 8 字节 + "é" 2 字节 + 35 个 "x"：主干共 45 字节，UUID_LENGTH 是 36，
    // 取尾 36 字节的切点落在字节 9，正好切在 "é" 的两个字节中间。
    let stem = format!("rollout-é{}", "x".repeat(35));
    let path = format!("/home/test/.codex/sessions/2026/09/19/{stem}.jsonl");
    let content = "{\"timestamp\":\"2026-09-19T03:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/work/repo\"}}\n";
    let (activity, fake) = mounted_with(&[(path.as_str(), content)]);

    let batch = collect(&activity, &fake).await;

    let evidence: Vec<&Evidence> = batch
        .evidence
        .iter()
        .filter(|evidence| evidence.session_id == stem)
        .collect();
    assert_eq!(
        evidence.len(),
        1,
        "取不出合法切片就退到整个主干，不能 panic"
    );
}

#[tokio::test]
async fn 偏移推进到文件尾_没有要撤回的来源() {
    let (activity, fake) = mounted();

    let batch = collect(&activity, &fake).await;

    for (path, contents) in fixture_files() {
        assert_eq!(
            batch.offsets[&path].bytes,
            contents.len() as u64,
            "{path} 的偏移该停在文件尾"
        );
    }
    assert!(batch.reset_sources.is_empty());
}

// ================================================================== 跨轮续读

/// 夹具一之后追加的新版用量记录：同一次响应的 `token_usage_record` 与回退的 `token_count`。
const APPENDED_USAGE: &str = concat!(
    r#"{"timestamp":"2026-09-19T03:10:00.000Z","ordinal":10,"type":"token_usage_record","payload":{"#,
    r#""turn_id":"01a09597-1b3c-7401-a8d7-000000000002","response_id":"resp-0002","#,
    r#""usage":{"input_tokens":50,"cached_input_tokens":10,"cache_write_input_tokens":0,"output_tokens":7}}}"#,
    "\n",
);
const APPENDED_COUNT: &str = concat!(
    r#"{"timestamp":"2026-09-19T03:10:00.000Z","ordinal":11,"type":"event_msg","payload":{"type":"token_count","#,
    r#""info":{"last_token_usage":{"input_tokens":50,"cached_input_tokens":10,"cache_write_input_tokens":0,"output_tokens":7}}}}"#,
    "\n",
);

/// 夹具一的路径与内容。
fn modern_file() -> (String, String) {
    let path = format!("{SESSIONS}/{MODERN}");
    let contents = fixture_files()
        .into_iter()
        .find(|(candidate, _)| *candidate == path)
        .expect("夹具一在")
        .1;
    (path, contents)
}

/// B2：同一个 adapter 两次 `activity()`（每次重新探测都会调）共用一个翻译器，
/// 第二个从已存偏移续读时还记得模型与「新版」标记。
#[tokio::test]
async fn 同一个_adapter_两次_activity_共用翻译器_续读不丢_token_也不重复计数() {
    let (path, contents) = modern_file();
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(&path, &contents)
            .build(),
    );
    let platform: Arc<dyn Platform> = fake.clone();
    let adapter = CodexAdapter::new(common::fixed_clock(now()));
    let installation = Installation::default();

    let first = adapter
        .activity(&installation, &platform)
        .expect("有活动能力");
    let none = |_: &str| -> Option<ReadOffset> { None };
    let stored = first.collect(now(), &none).await.unwrap().offsets;

    fake.write_as_string(
        &path,
        &format!("{contents}{APPENDED_USAGE}{APPENDED_COUNT}"),
    )
    .await
    .unwrap();
    let second = adapter
        .activity(&installation, &platform)
        .expect("有活动能力");
    let resume = move |path: &str| stored.get(path).cloned();
    let batch = second.collect(now(), &resume).await.unwrap();

    assert_eq!(
        described(&batch.evidence),
        ["tokens(r:resp-0002,gpt-5.6-sol,40/7/10/0,side:false)"],
        "丢了模型就没有 TokensUsed；出现 c: 就是把回退又算了一遍"
    );
}

/// B3：新进程（翻译器没有状态）非首轮续读一个老会话，续写的只是一条不开回合的用量记录。
/// 前缀只用来重建状态：几天前的完成回合不许再交出去，续写的 token 要带上前缀里的模型。
#[tokio::test]
async fn 新进程续读老会话_前缀只重建状态_不交出旧回合() {
    let (path, contents) = modern_file();
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(&path, format!("{contents}{APPENDED_USAGE}"))
            .build(),
    );
    let size = contents.len() as u64;
    let stored = ReadOffset::with_stat(size, size, now() - TimeDelta::days(3));
    let activity = CodexActivity::new(fake.clone(), SESSIONS, Arc::new(CodexTranslator::new()));
    let resume = move |_: &str| Some(stored.clone());

    let batch = activity.collect(now(), &resume).await.unwrap();

    assert!(
        !kinds(&batch.evidence).contains(&"TurnCompleted"),
        "前缀里的完成回合被再交出去了：{:?}",
        described(&batch.evidence)
    );
    assert_eq!(
        described(&batch.evidence),
        ["tokens(r:resp-0002,gpt-5.6-sol,40/7/10/0,side:false)"]
    );
    assert_eq!(
        batch.offsets[&path].bytes,
        size + APPENDED_USAGE.len() as u64
    );
}

// ================================================================== 游标里的翻译状态

/// 探针：翻译状态随游标落盘。adapter A 读完夹具，游标带着 `state`；换一个全新的 adapter
/// （新翻译器，模拟重启），追加一条 `token_usage_record` 与一条 `token_count` 后用存的游标续读：
/// 只读追加的字节（没有从 0 预热），token 带模型、`c:` 回退被滤掉。
#[tokio::test]
async fn 新翻译器从游标恢复状态续读_只读追加的字节_token_带模型_无_c_键() {
    let (path, contents) = modern_file();
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(&path, &contents)
            .build(),
    );
    let platform: Arc<dyn Platform> = fake.clone();
    let installation = Installation::default();
    let none = |_: &str| -> Option<ReadOffset> { None };
    let stored = CodexAdapter::new(common::fixed_clock(now()))
        .activity(&installation, &platform)
        .expect("有活动能力")
        .collect(now(), &none)
        .await
        .unwrap()
        .offsets;
    let has_state = stored[&path].state.is_some();

    let appended = format!("{APPENDED_USAGE}{APPENDED_COUNT}");
    fake.write_as_string(&path, &format!("{contents}{appended}"))
        .await
        .unwrap();
    let before = fake.bytes_read();
    let fresh = CodexAdapter::new(common::fixed_clock(now()))
        .activity(&installation, &platform)
        .expect("有活动能力");
    let resume = move |path: &str| stored.get(path).cloned();
    let batch = fresh.collect(now(), &resume).await.unwrap();

    assert_eq!(
        described(&batch.evidence),
        ["tokens(r:resp-0002,gpt-5.6-sol,40/7/10/0,side:false)"],
        "丢了模型就没有 TokensUsed；出现 c: 就是没认出新版"
    );
    assert_eq!(
        fake.bytes_read() - before,
        appended.len() as u64,
        "从游标恢复了状态就不该从 0 预热"
    );
    assert!(has_state, "游标带上了翻译状态");
}

/// 一条 `turn_context`：切换本文件之后 token 的模型。
fn context_line(model: &str) -> String {
    format!(r#"{{"timestamp":"{TS}","type":"turn_context","payload":{{"model":"{model}"}}}}"#)
        + "\n"
}

/// 一条新版 `token_usage_record`。
fn usage_line(response_id: &str, input: u64) -> String {
    format!(
        r#"{{"timestamp":"{TS}","type":"token_usage_record","payload":{{"response_id":"{response_id}","usage":{{"input_tokens":{input},"output_tokens":1}}}}}}"#
    ) + "\n"
}

/// 一轮证据里的 token：`(键, 模型)`。
fn token_models(batch: &ActivityBatch) -> Vec<(String, String)> {
    batch
        .evidence
        .iter()
        .filter_map(|item| match &item.kind {
            EvidenceKind::TokensUsed { key, model, .. } => Some((key.clone(), model.clone())),
            _ => None,
        })
        .collect()
}

fn pair(key: &str, model: &str) -> (String, String) {
    (key.to_string(), model.to_string())
}

/// 探针（O-55 的反例）：前半段模型 A，续写的一段先有一条 token、再 `turn_context` 换成 B。
/// 第一轮读到尾但批次作废（偏移没保存）；第二轮从作废前的游标重读，早先那条 token
/// 仍按 A 分桶——翻译状态跟着游标回退，不领先于偏移。
#[tokio::test]
async fn 批次作废后从旧游标重读_早先的_token_仍按旧模型分桶() {
    let prefix = format!("{}{}", context_line("model-a"), usage_line("resp-1", 3));
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(PATH, &prefix)
            .build(),
    );
    let activity = CodexActivity::new(fake.clone(), SESSIONS, Arc::new(CodexTranslator::new()));
    let none = |_: &str| -> Option<ReadOffset> { None };
    let saved = activity.collect(now(), &none).await.unwrap().offsets;

    let tail = format!(
        "{}{}{}",
        usage_line("resp-2", 5),
        context_line("model-b"),
        usage_line("resp-3", 7)
    );
    fake.write_as_string(PATH, &format!("{prefix}{tail}"))
        .await
        .unwrap();
    let resume = move |path: &str| saved.get(path).cloned();
    let voided = activity.collect(now(), &resume).await.unwrap();
    assert_eq!(
        token_models(&voided),
        [pair("r:resp-2", "model-a"), pair("r:resp-3", "model-b")]
    );

    let again = activity.collect(now(), &resume).await.unwrap();

    assert_eq!(
        token_models(&again),
        [pair("r:resp-2", "model-a"), pair("r:resp-3", "model-b")],
        "作废那一轮翻过的 turn_context 不该留在翻译器里"
    );
}

/// 探针：游标里的翻译状态版本不符（`version` 0）→ 翻译器不收，走预热：从 0 读整个文件，
/// 前缀的证据不交出、尾部照常，翻译状态从前缀重建后随新游标写回。
#[tokio::test]
async fn 游标状态版本不符_走预热_前缀不交出_尾部照常_状态重建() {
    let prefix = format!("{}{}", context_line("model-a"), usage_line("resp-1", 3));
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(PATH, &prefix)
            .build(),
    );
    let activity = CodexActivity::new(fake.clone(), SESSIONS, Arc::new(CodexTranslator::new()));
    let none = |_: &str| -> Option<ReadOffset> { None };
    let saved = activity.collect(now(), &none).await.unwrap().offsets;
    let stale = saved[PATH].clone().with_state(Some(
        r#"{"version":0,"has_usage_record":true,"sub_turns":[],"model":"stale"}"#.to_string(),
    ));

    let whole = format!("{prefix}{}", usage_line("resp-2", 5));
    fake.write_as_string(PATH, &whole).await.unwrap();
    let before = fake.bytes_read();
    let resume = move |_: &str| Some(stale.clone());
    let batch = activity.collect(now(), &resume).await.unwrap();

    assert_eq!(
        described(&batch.evidence),
        ["tokens(r:resp-2,model-a,5/1/0/0,side:false)"],
        "前缀的 meta 与 resp-1 不交出，尾部 token 用前缀里重建的模型"
    );
    assert_eq!(
        fake.bytes_read() - before,
        whole.len() as u64,
        "版本不符就从 0 预热"
    );
    let rebuilt: Value =
        serde_json::from_str(batch.offsets[PATH].state.as_deref().expect("状态写回游标"))
            .expect("状态是 JSON");
    assert_eq!(rebuilt["version"], json!(1));
    assert_eq!(rebuilt["model"], json!("model-a"));
}

// ================================================================== 辅助

/// 证据里绝不许出现的串：命令输出、命令本身、完整文件路径。
const SECRETS: [&str; 3] = [
    "should-never-reach-the-report",
    "secret.env",
    "/root/helper",
];

fn assert_no_secrets(evidence: &[Evidence]) {
    for item in evidence {
        // 连 `Debug` 一起看：字段加得再多也漏不过去。
        let rendered = format!("{}{:?}", describe(item), item);
        for secret in SECRETS {
            assert!(
                !rendered.contains(secret),
                "证据里漏出了 {secret}：{rendered}"
            );
        }
    }
}

fn model_of(evidence: &[Evidence]) -> String {
    match &only(evidence).kind {
        EvidenceKind::TokensUsed { model, .. } => model.clone(),
        other => panic!("期望 TokensUsed，收到 {other:?}"),
    }
}

fn token_keys(evidence: &[Evidence]) -> Vec<String> {
    evidence
        .iter()
        .filter_map(|item| match &item.kind {
            EvidenceKind::TokensUsed { key, .. } => Some(key.clone()),
            _ => None,
        })
        .collect()
}

/// 某个夹具文件产出的那一段证据。
fn from(batch: &ActivityBatch, relative: &str) -> Vec<Evidence> {
    let path = format!("{SESSIONS}/{relative}");
    let session = session_of(&path);
    batch
        .evidence
        .iter()
        .filter(|evidence| evidence.session_id == session)
        .cloned()
        .collect()
}

/// 文件名主干末尾的 uuid，用来把证据按文件分组。
fn session_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap();
    let stem = name.strip_suffix(".jsonl").unwrap();
    stem[stem.len() - 36..].to_string()
}

/// 挂好三份夹具的假平台。
fn mounted() -> (CodexActivity, Arc<FakePlatform>) {
    mounted_with(&[])
}

/// 三份夹具加上几个额外文件。
fn mounted_with(extra: &[(&str, &str)]) -> (CodexActivity, Arc<FakePlatform>) {
    let mut builder = FakePlatform::builder().now(now());
    for (path, contents) in fixture_files() {
        builder = builder.file(path, contents);
    }
    for (path, contents) in extra {
        builder = builder.file(*path, *contents);
    }
    let fake = Arc::new(builder.build());
    let activity = CodexActivity::new(fake.clone(), SESSIONS, Arc::new(CodexTranslator::new()));
    assert_eq!(activity.watched_directories(), [SESSIONS.to_string()]);
    (activity, fake)
}

async fn collect(activity: &CodexActivity, fake: &Arc<FakePlatform>) -> ActivityBatch {
    let lookup = |_: &str| -> Option<ReadOffset> { None };
    activity
        .collect(fake.now(), &lookup)
        .await
        .expect("这个实现从不失败")
}

/// 把 `fixtures/codex/sessions/` 下的夹具映射成「假文件系统路径 → 内容」，
/// 目录结构原样挂到 [`SESSIONS`] 下面。
fn fixture_files() -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/codex/sessions");
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files.sort();
    assert_eq!(files.len(), 3, "夹具应有三份 rollout 日志");
    files
}

fn walk(root: &Path, directory: &Path, files: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(directory).expect("读得到 rollout 夹具目录") {
        let path = entry.expect("读得到目录项").path();
        if path.is_dir() {
            walk(root, &path, files);
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .expect("夹具都在 root 下")
            .to_string_lossy()
            .replace('\\', "/");
        files.push((
            format!("{SESSIONS}/{relative}"),
            std::fs::read_to_string(&path).expect("读得到 rollout 夹具"),
        ));
    }
}

/// 缺 ordinal 属于已有回退合同；同批过滤不能只认 c:，也不能误删新版的 n:。
#[tokio::test]
async fn 无_ordinal_回退被新版取代且无_response_id_的新版保留() {
    for response_id in [Some("resp-new"), None] {
        let mut old = event(
            2,
            json!({"info":{"last_token_usage":{"input_tokens":80,"output_tokens":20}}}),
            "token_count",
        );
        old.remove("ordinal");
        let mut usage = json!({"usage":{"input_tokens":80,"output_tokens":20}});
        if let Some(id) = response_id {
            usage["response_id"] = json!(id);
        }
        let meta = top("turn_context", 1, json!({"model":"gpt-5.6-sol"}));
        let modern = top("token_usage_record", 3, usage);
        let lines = [meta, old.clone(), modern, old];
        let contents: String = lines
            .iter()
            .map(|line| format!("{}\n", serde_json::to_string(line).unwrap()))
            .collect();
        let fake = Arc::new(FakePlatform::builder().file(PATH, contents).build());
        let activity = CodexActivity::new(fake, SESSIONS, Arc::new(CodexTranslator::new()));
        let mut batches = Vec::new();
        activity
            .collect_stream(now(), &|_| None, &mut |batch| {
                batches.push(batch);
                true
            })
            .await
            .unwrap();
        assert_eq!(batches.len(), 1);
        let tokens: Vec<_> = batches[0]
            .evidence
            .iter()
            .filter_map(|e| match &e.kind {
                EvidenceKind::TokensUsed {
                    key, input, output, ..
                } => Some((key, input + output)),
                _ => None,
            })
            .collect();
        assert_eq!(tokens.len(), 1, "仅新版留下，首条新版之后的回退也不能计入");
        assert_eq!(tokens[0].1, 100);
        assert_eq!(tokens[0].0.starts_with("r:"), response_id.is_some());
        assert_eq!(tokens[0].0.starts_with("n:"), response_id.is_none());
        assert!(
            !batches[0].offsets[PATH]
                .state
                .as_ref()
                .unwrap()
                .contains("fallback_count_keys")
        );
    }
}
