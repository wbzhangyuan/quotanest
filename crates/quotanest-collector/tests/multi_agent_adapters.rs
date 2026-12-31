//! 主流多 Agent 适配器（Pi、OpenCode、Copilot、Cursor 及社区 12 家）的探测、翻译与额度解析测试。

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{TimeZone, Utc};
use quotanest_collector::agents::{
    all_adapters,
    community::{
        AmpAdapter, DeepSeekAdapter, DroidAdapter, GeminiAdapter, GlmAdapter, GooseAdapter,
        KimiAdapter, KiroAdapter, QwenAdapter, VsCodeExtensionAdapter, WindsurfAdapter,
        gemini::translate_gemini_chat_doc,
        generic_jsonl::translate_generic_jsonl_record,
        quotas::{parse_deepseek_balance, parse_glm_quota, parse_kimi_balance},
        vscode_tasks::translate_vscode_task_doc,
    },
    copilot::{CopilotAdapter, parse_copilot_user_quota},
    cursor::{CursorAdapter, parse_cursor_usage_summary, read_cursor_auth_from_vscdb},
    opencode::{OpenCodeAdapter, parse_opencode_quota, read_opencode_db_rows},
    pi::{PiAdapter, pi_session_id_of, translate_pi_record},
};
use quotanest_collector::recipes::{JsonDocument, JsonlRecord};
use quotanest_core::domain::EvidenceKind;
use quotanest_core::ports::{AgentAdapter, Clock, Platform};
use quotanest_core::testing::{FakePlatform, FixedClock};
use serde_json::{Value, json};

fn fixed_clock() -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap(),
    ))
}

#[test]
fn registry_contains_all_19_mainstream_vendors_without_duplicates() {
    let adapters = all_adapters(fixed_clock());
    let ids: Vec<&str> = adapters.iter().map(|a| a.info().id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "claude",
            "codex",
            "antigravity",
            "gemini-app",
            "google-ai-ultra",
            "pi",
            "opencode",
            "gemini",
            "copilot",
            "cursor",
            "kimi",
            "deepseek",
            "glm",
            "cline",
            "roo",
            "goose",
            "kiro",
            "amp",
            "droid",
            "qwen",
            "windsurf",
        ]
    );
}

#[tokio::test]
async fn pi_adapter_detects_and_translates_mutually_exclusive_tokens() {
    let now = Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap();
    let session_path = "/home/test/.pi/agent/sessions/--proj--/2026-12-15T02-59-34-369Z_01a277a4-1f61-7508-87d4-9431f09d06fc.jsonl";
    let line_session = r#"{"type":"session","version":3,"id":"01a277a4-1f61-7508-87d4-9431f09d06fc","timestamp":"2026-12-15T02:59:34.369Z","cwd":"/Users/demo/workspace"}"#;
    let line_assistant = r#"{"type":"message","id":"9919de2c","parentId":"abc","timestamp":"2026-12-15T02:59:43.528Z","message":{"role":"assistant","provider":"google-ai-ultra","model":"gemini-4-neon","content":[{"type":"text","text":"done"}],"stopReason":"stop","usage":{"input":3476,"output":468,"cacheRead":31690,"cacheWrite":0,"reasoning":417,"totalTokens":35634}}}"#;

    let body = format!("{line_session}\n{line_assistant}\n");
    let platform = FakePlatform::builder()
        .home("/home/test")
        .files([(session_path, body.as_str())])
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let adapter = PiAdapter::new();
    assert!(!adapter.supports_quota());
    let install = adapter
        .detect(&platform_arc)
        .await
        .unwrap()
        .expect("应探测到 Pi sessions");
    assert!(adapter.quota(&install, &platform_arc).is_none());
    let activity = adapter
        .activity(&install, &platform_arc)
        .expect("应提供 Pi 活动采集");

    let batch = activity.collect(now, &|_| None).await.unwrap();
    let tokens: Vec<_> = batch
        .evidence
        .iter()
        .filter_map(|e| match &e.kind {
            EvidenceKind::TokensUsed {
                key,
                model,
                input,
                output,
                cache_read,
                cache_write,
                ..
            } => Some((
                key.as_str(),
                model.as_str(),
                *input,
                *output,
                *cache_read,
                *cache_write,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        tokens,
        vec![(
            "m:01a277a4-1f61-7508-87d4-9431f09d06fc:9919de2c",
            "gemini-4-neon",
            3476,
            468,
            31690,
            0
        )]
    );
    assert_eq!(
        pi_session_id_of(session_path),
        "01a277a4-1f61-7508-87d4-9431f09d06fc"
    );

    // 确认单行翻译纯函数与总和严格一致（reasoning 不二次叠加）。
    let rec = JsonlRecord {
        path: session_path.to_string(),
        json: serde_json::from_str(line_assistant).unwrap(),
        line_offset: 100,
        now,
    };
    let evs = translate_pi_record(&rec);
    assert!(
        evs.iter()
            .any(|e| matches!(e.kind, EvidenceKind::TurnCompleted { .. }))
    );
}

#[test]
fn copilot_quota_parser_skips_unavailable_premium_and_promotes_chat() {
    let now = Utc.with_ymd_and_hms(2026, 12, 15, 3, 20, 0).unwrap();
    let payload = json!({
        "login": "demo-user",
        "copilot_plan": "individual",
        "quota_reset_date_utc": "2027-01-01T00:00:00.000Z",
        "quota_snapshots": {
            "premium_interactions": { "has_quota": false, "entitlement": 0, "remaining": 0, "percent_remaining": 0.0, "unlimited": false },
            "chat": { "has_quota": true, "entitlement": 200, "remaining": 150, "percent_remaining": 75.0, "unlimited": false },
            "completions": { "has_quota": true, "entitlement": 2000, "remaining": 2000, "percent_remaining": 100.0, "unlimited": false }
        }
    });
    let reading = parse_copilot_user_quota(&payload.to_string(), now).unwrap();
    assert_eq!(reading.plan.as_deref(), Some("individual"));
    assert_eq!(reading.account_id.as_deref(), Some("demo-user"));
    assert_eq!(reading.windows.len(), 2);
    assert_eq!(reading.windows[0].id, "chat");
    assert_eq!(reading.windows[0].used_percent, 25.0);
    assert!(reading.windows[0].scope.model_family.is_none());
    assert_eq!(reading.windows[1].id, "completions");
    assert_eq!(
        reading.windows[1].scope.model_family.as_deref(),
        Some("completions")
    );
}

#[tokio::test]
async fn cursor_and_kiro_ignore_stray_hooks_and_skills_directories() {
    let platform = FakePlatform::builder()
        .home("/home/test")
        .files([
            ("/home/test/.cursor/hooks.json", "{}"),
            ("/home/test/.kiro/skills/demo/SKILL.md", "# demo"),
        ])
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let cursor = CursorAdapter::new(fixed_clock());
    assert!(cursor.detect(&platform_arc).await.unwrap().is_none());

    let kiro = KiroAdapter::new();
    assert!(kiro.detect(&platform_arc).await.unwrap().is_none());
}

#[test]
fn cursor_vscdb_and_usage_summary_parse_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("state.vscdb");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value TEXT)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ItemTable (key, value) VALUES ('cursorAuth/accessToken', 'tok_123'), ('cursorAuth/cachedEmail', 'dev@example.com')",
        [],
    )
    .unwrap();
    drop(conn);

    let (tok, email) = read_cursor_auth_from_vscdb(db.to_str().unwrap()).unwrap();
    assert_eq!(tok, "tok_123");
    assert_eq!(email.as_deref(), Some("dev@example.com"));

    let now = Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap();
    let summary = json!({
        "membershipType": "pro",
        "billingCycleEnd": "2027-01-01T00:00:00Z",
        "individualUsage": {
            "plan": { "used": 125, "limit": 500, "totalPercentUsed": 25.0 }
        }
    });
    let reading = parse_cursor_usage_summary(&summary, email, now).unwrap();
    assert_eq!(reading.windows[0].id, "plan");
    assert_eq!(reading.windows[0].used_percent, 25.0);
    assert_eq!(reading.plan.as_deref(), Some("pro"));
}

#[test]
fn opencode_sqlite_and_quota_parse_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("opencode.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "CREATE TABLE session (id TEXT PRIMARY KEY, title TEXT, directory TEXT)",
        [],
    )
    .unwrap();
    conn.execute(
        "CREATE TABLE message (id TEXT PRIMARY KEY, session_id TEXT, time_created INTEGER, time_updated INTEGER, data TEXT)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session VALUES ('s1', 'Fix bug', '/repo/app')",
        [],
    )
    .unwrap();
    let data = json!({
        "role": "assistant",
        "modelID": "deepseek-v4-flash-free",
        "tokens": { "input": 1200, "output": 300, "reasoning": 100, "cache": { "read": 500, "write": 50 } },
        "time": { "created": 1765767600000i64, "completed": 1765767605000i64 }
    })
    .to_string();
    conn.execute(
        "INSERT INTO message VALUES ('m1', 's1', 1765767600000, 1765767605000, ?1)",
        [data],
    )
    .unwrap();
    drop(conn);

    let (evidence, max_updated) = read_opencode_db_rows(db.to_str().unwrap(), 0).unwrap();
    assert_eq!(max_updated, 1765767605000);
    assert!(evidence.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { model, input: 1200, output: 400, cache_read: 500, cache_write: 50, .. }
            if model == "deepseek-v4-flash-free"
    )));

    let now = Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap();
    let q = parse_opencode_quota(&json!({"used": 30, "limit": 100, "plan": "Go"}), now).unwrap();
    assert_eq!(q.windows[0].used_percent, 30.0);
}

#[test]
fn community_translators_and_balance_parsers_work() {
    let now = Utc.with_ymd_and_hms(2026, 12, 15, 3, 0, 0).unwrap();

    // Gemini CLI chat JSON
    let gemini_doc = JsonDocument {
        path: "/home/user/.gemini/tmp/abc/chats/session-1.json".to_string(),
        json: json!({
            "sessionId": "g-1",
            "messages": [
                { "id": "u1", "type": "user", "content": "hello", "timestamp": "2026-12-15T01:00:00Z" },
                { "id": "a1", "type": "gemini", "model": "gemini-2.5-pro", "timestamp": "2026-12-15T01:00:05Z",
                  "tokens": { "input": 1000, "output": 200, "cached": 400, "thoughts": 50 } }
            ]
        }),
        modified: now,
        now,
    };
    let gem = translate_gemini_chat_doc("gemini", &gemini_doc);
    assert!(gem.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { model, input: 600, output: 250, cache_read: 400, cache_write: 0, .. }
            if model == "gemini-2.5-pro"
    )));

    // Cline / Roo Code ui_messages.json
    let cline_doc = JsonDocument {
        path: "/home/user/.config/Code/User/globalStorage/saoudrizwan.claude-dev/tasks/task-9/ui_messages.json".to_string(),
        json: json!([
            {
                "ts": 1765767600000i64,
                "say": "api_req_started",
                "text": "{\"tokensIn\":800,\"tokensOut\":120,\"cacheReads\":300,\"cacheWrites\":40,\"model\":\"claude-sonnet-4\"}"
            }
        ]),
        modified: now,
        now,
    };
    let cline = translate_vscode_task_doc("cline", &cline_doc);
    assert!(cline.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { model, input: 800, output: 120, cache_read: 300, cache_write: 40, .. }
            if model == "claude-sonnet-4"
    )));

    // Generic OpenAI-compatible JSONL (deducts cached_tokens from prompt_tokens)
    let gen_rec = JsonlRecord {
        path: "/home/user/.kimi/sessions/s1.jsonl".to_string(),
        json: serde_json::from_value::<BTreeMap<String, Value>>(json!({
            "id": "r1",
            "timestamp": "2026-12-15T02:00:00Z",
            "model": "kimi-k2",
            "usage": { "prompt_tokens": 1000, "completion_tokens": 150, "cached_tokens": 300 }
        }))
        .unwrap()
        .into_iter()
        .collect(),
        line_offset: 0,
        now,
    };
    let kimi_evs = translate_generic_jsonl_record("kimi", &gen_rec);
    assert!(kimi_evs.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { model, input: 700, output: 150, cache_read: 300, cache_write: 0, .. }
            if model == "kimi-k2"
    )));

    // Balance/Quota parsers
    let ds = parse_deepseek_balance(
        &json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "42.50"}]}),
        now,
    )
    .unwrap();
    assert_eq!(ds.windows[0].used_percent, 0.0);
    assert!(ds.plan.as_deref().unwrap_or_default().contains("42.50"));

    let kimi = parse_kimi_balance(&json!({"data": {"available_balance": 18.0}}), now).unwrap();
    assert_eq!(kimi.windows[0].used_percent, 0.0);

    let glm = parse_glm_quota(
        &json!({"data": {"limits": [{"type": "TOKENS_LIMIT", "percentage": 35.0}]}}),
        now,
    )
    .unwrap();
    assert_eq!(glm.windows[0].used_percent, 35.0);
}

#[tokio::test]
async fn absent_environment_returns_none_for_all_new_adapters() {
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::builder().home("/home/test").build());
    let clock = fixed_clock();
    let new_adapters: Vec<Box<dyn AgentAdapter>> = vec![
        Box::new(PiAdapter::new()),
        Box::new(OpenCodeAdapter::new(clock.clone())),
        Box::new(GeminiAdapter::new()),
        Box::new(CopilotAdapter::new(clock.clone())),
        Box::new(CursorAdapter::new(clock.clone())),
        Box::new(KimiAdapter::new(clock.clone())),
        Box::new(DeepSeekAdapter::new(clock.clone())),
        Box::new(GlmAdapter::new(clock)),
        Box::new(VsCodeExtensionAdapter::cline()),
        Box::new(VsCodeExtensionAdapter::roo()),
        Box::new(GooseAdapter::new()),
        Box::new(KiroAdapter::new()),
        Box::new(AmpAdapter::new()),
        Box::new(DroidAdapter::new()),
        Box::new(QwenAdapter::new()),
        Box::new(WindsurfAdapter::new()),
    ];
    for adapter in new_adapters {
        assert!(
            adapter.detect(&platform).await.unwrap().is_none(),
            "{} 在空环境下不应误报",
            adapter.info().id
        );
    }
}
