//! Antigravity (agy) 活动翻译与适配器测试。
//!
//! 覆盖：`transcript.jsonl` 路径匹配（跳过 `transcript_full.jsonl`）、互斥 token 计数、
//! 全部有效模型采集、空模型/全零过滤、可选缓存写入键兼容、幂等键与回退、
//! 增量续读与文件重写撤回，以及 `AntigravityAdapter::detect` / `quota` / `activity`。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_collector::agents::antigravity::{
    AGY_USAGE_ARGUMENTS, ANTIGRAVITY_BRAIN_KEY, ANTIGRAVITY_CLI_BRAIN_KEY, ANTIGRAVITY_HOME_ENV,
    ANTIGRAVITY_HOME_KEY, ANTIGRAVITY_ORCA_SESSIONS_KEY, AntigravityActivity, AntigravityAdapter,
    AntigravityQuota, DEFAULT_WINDOW_IDS, accepts_antigravity_transcript, parse_antigravity_usage,
    parse_app_storage_email, translate_antigravity_record,
};
use quotanest_collector::recipes::JsonlRecord;
use quotanest_core::domain::{EvidenceKind, Installation, QuotaErrorKind, QuotaScope};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PlatformFileSystem, QuotaCapability,
    ReadOffset,
};
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use serde_json::{Map, Value, json};

fn t(text: &str) -> DateTime<Utc> {
    text.parse().expect("合法 UTC 时间")
}

fn record(path: &str, line_offset: u64, value: Value) -> JsonlRecord {
    let Value::Object(json) = value else {
        panic!("测试记录必须是 JSON 对象");
    };
    JsonlRecord {
        path: path.to_string(),
        json,
        line_offset,
        now: t("2026-11-19T13:05:00Z"),
    }
}

#[test]
fn 只接收transcript而不接收transcript_full或其他日志() {
    assert!(accepts_antigravity_transcript(
        "/Users/u/.gemini/antigravity/brain/conv-1/.system_generated/logs/transcript.jsonl"
    ));
    assert!(accepts_antigravity_transcript(
        r"C:\Users\u\.gemini\antigravity\brain\conv-1\.system_generated\logs\transcript.jsonl"
    ));
    assert!(!accepts_antigravity_transcript(
        "/Users/u/.gemini/antigravity/brain/conv-1/.system_generated/logs/transcript_full.jsonl"
    ));
    assert!(!accepts_antigravity_transcript(
        "/Users/u/.gemini/antigravity/brain/conv-1/other.jsonl"
    ));
    assert!(!accepts_antigravity_transcript(
        "/Users/u/.gemini/antigravity/brain/conv-1/.system_generated/logs/transcript.json"
    ));
}

#[test]
fn 翻译planner响应保留互斥四项计数并支持所有模型与缓存写入兼容() {
    let path =
        "/Users/u/.gemini/antigravity/brain/837fb8a0/.system_generated/logs/transcript.jsonl";
    let gemini = translate_antigravity_record(&record(
        path,
        128,
        json!({
            "step_index": 9,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-11-19T12:52:06Z",
            "model": "gemini-4-neon-high",
            "input_tokens": 2521,
            "output_tokens": 495,
            "cache_read_tokens": 15549,
            "content": "完成回复"
        }),
    ));

    assert_eq!(gemini.len(), 3);
    assert_eq!(gemini[0].session_id, "837fb8a0");
    assert_eq!(
        gemini[0].kind,
        EvidenceKind::SessionMeta {
            title: None,
            workspace: None,
            model: Some("gemini-4-neon-high".to_string()),
            entrypoint: None,
        }
    );
    assert_eq!(
        gemini[1].kind,
        EvidenceKind::TokensUsed {
            source: path.to_string(),
            key: "s:837fb8a0:9".to_string(),
            model: "gemini-4-neon-high".to_string(),
            input: 2521,
            output: 495,
            cache_read: 15549,
            cache_write: 0,
        }
    );
    assert_eq!(
        gemini[2].kind,
        EvidenceKind::TurnCompleted {
            message: Some("完成回复".to_string()),
        }
    );

    // 放开统计 agy 全部模型（如切换到 Claude），并兼容未来可能出现的缓存写入键。
    let claude_on_agy = translate_antigravity_record(&record(
        path,
        512,
        json!({
            "step_index": 12,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-11-19T12:53:00Z",
            "model": "claude-sonnet-4-6",
            "input_tokens": 100,
            "output_tokens": 50,
            "cache_read_tokens": 300,
            "cache_creation_tokens": 80,
            "tool_calls": [{"name": "read_file", "args": {}}]
        }),
    ));
    let tokens = claude_on_agy
        .iter()
        .find_map(|item| match &item.kind {
            EvidenceKind::TokensUsed {
                key,
                model,
                input,
                output,
                cache_read,
                cache_write,
                ..
            } => Some((
                key.clone(),
                model.clone(),
                *input,
                *output,
                *cache_read,
                *cache_write,
            )),
            _ => None,
        })
        .expect("应产出 TokensUsed");
    assert_eq!(
        tokens,
        (
            "s:837fb8a0:12".to_string(),
            "claude-sonnet-4-6".to_string(),
            100,
            50,
            300,
            80
        )
    );
    assert!(claude_on_agy.iter().any(|item| matches!(
        &item.kind,
        EvidenceKind::ToolActivity {
            tool: Some(name),
            ..
        } if name == "read_file"
    )));
    // 带 tool_calls 时不发 TurnCompleted。
    assert!(
        !claude_on_agy
            .iter()
            .any(|item| matches!(item.kind, EvidenceKind::TurnCompleted { .. }))
    );
}

#[test]
fn 缺失step_index时回退行偏移键且过滤空模型与全零记录() {
    let path = "/Users/u/.gemini/antigravity/brain/conv-2/.system_generated/logs/transcript.jsonl";

    let no_step = translate_antigravity_record(&record(
        path,
        256,
        json!({
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-11-19T13:00:00Z",
            "model": "gemini-3.5-flash",
            "input_tokens": 10,
            "output_tokens": 2
        }),
    ));
    assert!(no_step.iter().any(|item| matches!(
        &item.kind,
        EvidenceKind::TokensUsed { key, .. } if key == &format!("n:{path}:256")
    )));

    // 缺失 model 或四项全零不产出 TokensUsed。
    let empty_model = translate_antigravity_record(&record(
        path,
        300,
        json!({
            "step_index": 2,
            "type": "PLANNER_RESPONSE",
            "status": "ERROR",
            "created_at": "2026-11-19T13:01:00Z",
            "model": "  ",
            "input_tokens": 100
        }),
    ));
    assert!(
        !empty_model
            .iter()
            .any(|item| matches!(item.kind, EvidenceKind::TokensUsed { .. }))
    );
    assert!(
        empty_model
            .iter()
            .any(|item| matches!(item.kind, EvidenceKind::TurnInterrupted))
    );

    let all_zero = translate_antigravity_record(&record(
        path,
        360,
        json!({
            "step_index": 3,
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-11-19T13:02:00Z",
            "model": "gemini-4-neon-high",
            "input_tokens": 0,
            "output_tokens": 0,
            "cache_read_tokens": 0
        }),
    ));
    assert!(
        !all_zero
            .iter()
            .any(|item| matches!(item.kind, EvidenceKind::TokensUsed { .. }))
    );

    // USER_INPUT 产出 SessionMeta 与 TurnStarted；GENERIC / SYSTEM_MESSAGE 忽略。
    let user = translate_antigravity_record(&record(
        path,
        0,
        json!({
            "step_index": 0,
            "type": "USER_INPUT",
            "status": "DONE",
            "created_at": "2026-11-19T12:59:00Z",
            "content": "  查一下 token  "
        }),
    ));
    assert_eq!(user.len(), 2);
    assert_eq!(
        user[0].kind,
        EvidenceKind::SessionMeta {
            title: Some("查一下 token".to_string()),
            workspace: None,
            model: None,
            entrypoint: None,
        }
    );
    assert_eq!(
        user[1].kind,
        EvidenceKind::TurnStarted {
            turn_id: "s0".to_string(),
        }
    );

    let generic = translate_antigravity_record(&record(
        path,
        64,
        json!({
            "step_index": 1,
            "type": "GENERIC",
            "created_at": "2026-11-19T12:59:05Z",
            "model": "gemini-4-neon-high",
            "input_tokens": 999
        }),
    ));
    assert!(generic.is_empty());

    // 缺少 created_at 整条丢弃。
    let mut missing_time = Map::new();
    missing_time.insert("type".to_string(), json!("PLANNER_RESPONSE"));
    missing_time.insert("model".to_string(), json!("gemini-4-neon-high"));
    missing_time.insert("input_tokens".to_string(), json!(50));
    assert!(
        translate_antigravity_record(&JsonlRecord {
            path: path.to_string(),
            json: missing_time,
            line_offset: 0,
            now: t("2026-11-19T13:05:00Z"),
        })
        .is_empty()
    );
}

#[tokio::test]
async fn 增量采集只读transcript跳过transcript_full并正确处理续读与重写() {
    let brain = "/home/user/.gemini/antigravity/brain";
    let compact = format!("{brain}/conv-a/.system_generated/logs/transcript.jsonl");
    let full = format!("{brain}/conv-a/.system_generated/logs/transcript_full.jsonl");
    let line1 = "{\"step_index\":1,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-11-19T12:59:01Z\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":100,\"output_tokens\":20,\"cache_read_tokens\":0}\n";
    let line2 = "{\"step_index\":4,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-11-19T12:59:13Z\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":50,\"output_tokens\":10,\"cache_read_tokens\":100}\n";

    let fake = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .directory(brain)
            .file(&compact, line1)
            .file(&full, line1)
            .build(),
    );
    let platform: Arc<dyn Platform> = fake.clone();
    let activity = AntigravityActivity::new(platform, brain);
    assert_eq!(activity.watched_directories(), [brain]);

    let mut offsets: BTreeMap<String, ReadOffset> = BTreeMap::new();
    let batch1 = activity
        .collect(t("2026-11-19T13:00:00Z"), &|p| offsets.get(p).cloned())
        .await
        .expect("首轮采集应成功");
    assert!(batch1.reset_sources.is_empty());
    assert_eq!(batch1.offsets.len(), 1);
    assert!(batch1.offsets.contains_key(&compact));
    assert!(!batch1.offsets.contains_key(&full));
    let tokens1: Vec<_> = batch1
        .evidence
        .iter()
        .filter(|e| matches!(e.kind, EvidenceKind::TokensUsed { .. }))
        .collect();
    assert_eq!(tokens1.len(), 1);
    offsets.extend(batch1.offsets);

    // 追加一行：只读新增字节。
    fake.write_as_string(&compact, &format!("{line1}{line2}"))
        .await
        .unwrap();
    let batch2 = activity
        .collect(t("2026-11-19T13:01:00Z"), &|p| offsets.get(p).cloned())
        .await
        .expect("续读应成功");
    assert!(batch2.reset_sources.is_empty());
    let tokens2: Vec<_> = batch2
        .evidence
        .iter()
        .filter_map(|e| match &e.kind {
            EvidenceKind::TokensUsed {
                key,
                input,
                output,
                cache_read,
                ..
            } => Some((key.as_str(), *input, *output, *cache_read)),
            _ => None,
        })
        .collect();
    assert_eq!(tokens2, [("s:conv-a:4", 50, 10, 100)]);
    offsets.extend(batch2.offsets);

    // 文件截断重写：报告 reset_sources 并从头重读。
    fake.write_as_string(&compact, line2).await.unwrap();
    let batch3 = activity
        .collect(t("2026-11-19T13:02:00Z"), &|p| offsets.get(p).cloned())
        .await
        .expect("重写后重读应成功");
    assert_eq!(batch3.reset_sources, vec![compact]);
    assert!(batch3.evidence.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { key, .. } if key == "s:conv-a:4"
    )));
}

fn fixed_clock() -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(t("2026-11-19T14:20:00Z")))
}

#[tokio::test]
async fn 适配器按双目录与cli探测支持环境变量覆盖与按能力装配() {
    let adapter = AntigravityAdapter::new(fixed_clock());
    assert_eq!(adapter.info().id, "antigravity");
    assert_eq!(adapter.info().display_name, "Antigravity");
    assert_eq!(
        DEFAULT_WINDOW_IDS,
        &["antigravity:gemini-5h", "antigravity:gemini-weekly"]
    );

    // 目录与 CLI 都不存在 → 未安装。
    let absent: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .build(),
    );
    assert!(adapter.detect(&absent).await.unwrap().is_none());

    // 仅存在桌面与 CLI 两个 brain 目录，无 agy CLI → 只有活动能力（双根）、无额度能力。
    let default_brain = "/home/user/.gemini/antigravity/brain";
    let cli_brain = "/home/user/.gemini/antigravity-cli/brain";
    let transcripts_only: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .directory(default_brain)
            .directory(cli_brain)
            .build(),
    );
    let installed = adapter
        .detect(&transcripts_only)
        .await
        .unwrap()
        .expect("应当检测到 Antigravity");
    assert!(installed.executable.is_none());
    assert_eq!(
        installed.data_directories,
        vec![default_brain.to_string(), cli_brain.to_string()]
    );
    assert_eq!(
        installed
            .details
            .get(ANTIGRAVITY_HOME_KEY)
            .map(String::as_str),
        Some("/home/user/.gemini/antigravity")
    );
    assert_eq!(
        installed
            .details
            .get(ANTIGRAVITY_BRAIN_KEY)
            .map(String::as_str),
        Some(default_brain)
    );
    assert_eq!(
        installed
            .details
            .get(ANTIGRAVITY_CLI_BRAIN_KEY)
            .map(String::as_str),
        Some(cli_brain)
    );
    assert!(adapter.quota(&installed, &transcripts_only).is_none());
    let activity = adapter
        .activity(&installed, &transcripts_only)
        .expect("应返回活动能力");
    assert_eq!(activity.watched_directories(), [default_brain, cli_brain]);

    // 仅安装 agy CLI、尚未产生 brain 目录 → 有额度能力、无活动能力。
    let agy_bin = "/home/user/.local/bin/agy";
    let cli_only: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .file(agy_bin, "")
            .build(),
    );
    let installed_cli = adapter
        .detect(&cli_only)
        .await
        .unwrap()
        .expect("仅装 CLI 也应当检测到");
    assert_eq!(installed_cli.executable.as_deref(), Some(agy_bin));
    assert!(installed_cli.data_directories.is_empty());
    assert!(adapter.quota(&installed_cli, &cli_only).is_some());
    assert!(adapter.activity(&installed_cli, &cli_only).is_none());

    // 环境变量 ANTIGRAVITY_HOME 优先覆盖默认路径（不额外并入默认 cliBrain）。
    let custom_home = "/custom/agy";
    let custom_brain = "/custom/agy/brain";
    let overridden: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .env(ANTIGRAVITY_HOME_ENV, custom_home)
            .directory(custom_brain)
            .directory(cli_brain)
            .build(),
    );
    let installed_custom = adapter
        .detect(&overridden)
        .await
        .unwrap()
        .expect("环境变量覆盖路径应当检测到");
    assert_eq!(
        installed_custom
            .details
            .get(ANTIGRAVITY_BRAIN_KEY)
            .map(String::as_str),
        Some(custom_brain)
    );
    assert!(
        !installed_custom
            .details
            .contains_key(ANTIGRAVITY_CLI_BRAIN_KEY)
    );
    assert_eq!(
        installed_custom.data_directories,
        vec![custom_brain.to_string()]
    );

    // 手搓空 details 的 Installation 时回退到平台路径。
    let fallback_activity = adapter
        .activity(&Installation::default(), &overridden)
        .expect("空 details 应回退构造活动能力");
    assert_eq!(fallback_activity.watched_directories(), [custom_brain]);
}

#[tokio::test]
async fn 探测并定向采集orca托管的agy_sessions目录且跳过杂项与transcript_full() {
    let adapter = AntigravityAdapter::new(fixed_clock());
    let orca_sessions = "/home/user/Library/Application Support/orca/agy-sessions";
    let transcript =
        format!("{orca_sessions}/a0c9bc88/brain/46a0faea/.system_generated/logs/transcript.jsonl");
    let transcript_full = format!(
        "{orca_sessions}/a0c9bc88/brain/46a0faea/.system_generated/logs/transcript_full.jsonl"
    );
    let noise_chunk =
        format!("{orca_sessions}/a0c9bc88/brain/46a0faea/.system_generated/logs/chunks/0001.jsonl");
    let noise_builtin = format!("{orca_sessions}/a0c9bc88/builtin/skills/demo.jsonl");
    let line = "{\"step_index\":13,\"source\":\"MODEL\",\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-12-21T14:10:05Z\",\"model\":\"gemini-4-neon-high\",\"input_tokens\":7607,\"cache_read_tokens\":44170,\"output_tokens\":1016}\n";

    let fake = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .file(&transcript, line)
            .file(&transcript_full, line)
            .file(&noise_chunk, line)
            .file(&noise_builtin, line)
            .build(),
    );
    let platform: Arc<dyn Platform> = fake.clone();

    let installed = adapter
        .detect(&platform)
        .await
        .unwrap()
        .expect("仅有 Orca agy-sessions 时也应当检测到 Antigravity");
    assert_eq!(installed.data_directories, vec![orca_sessions.to_string()]);
    assert_eq!(
        installed
            .details
            .get(ANTIGRAVITY_ORCA_SESSIONS_KEY)
            .map(String::as_str),
        Some(orca_sessions)
    );

    let activity = adapter
        .activity(&installed, &platform)
        .expect("应启用 Orca agy-sessions 活动采集");
    assert_eq!(activity.watched_directories(), [orca_sessions]);

    let mut offsets: BTreeMap<String, ReadOffset> = BTreeMap::new();
    let batch = activity
        .collect(t("2026-12-21T14:11:00Z"), &|p| offsets.get(p).cloned())
        .await
        .expect("应成功采集 Orca agy-sessions 转录");
    assert_eq!(batch.offsets.len(), 1);
    assert!(batch.offsets.contains_key(&transcript));
    assert!(!batch.offsets.contains_key(&transcript_full));
    assert!(!batch.offsets.contains_key(&noise_chunk));
    assert!(!batch.offsets.contains_key(&noise_builtin));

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
                ..
            } => Some((
                e.session_id.as_str(),
                key.as_str(),
                model.as_str(),
                *input,
                *output,
                *cache_read,
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        tokens,
        [(
            "46a0faea",
            "s:46a0faea:13",
            "gemini-4-neon-high",
            7607,
            1016,
            44170
        )]
    );
    offsets.extend(batch.offsets);

    // 新建第二个 Orca 会话目录后，下一轮采集立即可发现并增量入账。
    let transcript2 =
        format!("{orca_sessions}/deadbeef/brain/9999aaaa/.system_generated/logs/transcript.jsonl");
    let line2 = "{\"step_index\":2,\"type\":\"PLANNER_RESPONSE\",\"status\":\"DONE\",\"created_at\":\"2026-12-21T14:12:00Z\",\"model\":\"gemini-4-hydrogen-tiered-high\",\"input_tokens\":300,\"output_tokens\":80,\"cache_read_tokens\":5000}\n";
    fake.write_as_string(&transcript2, line2).await.unwrap();
    let batch2 = activity
        .collect(t("2026-12-21T14:12:30Z"), &|p| offsets.get(p).cloned())
        .await
        .expect("新会话目录应被动态发现");
    assert_eq!(batch2.offsets.len(), 1);
    assert!(batch2.offsets.contains_key(&transcript2));
    assert!(batch2.evidence.iter().any(|e| matches!(
        &e.kind,
        EvidenceKind::TokensUsed { key, model, .. }
            if key == "s:9999aaaa:2" && model == "gemini-4-hydrogen-tiered-high"
    )));

    // 环境变量 ANTIGRAVITY_HOME 显式覆盖时不自动并入默认 Orca agy-sessions。
    let overridden: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .executable_search_path(Vec::<String>::new())
            .env(ANTIGRAVITY_HOME_ENV, "/custom/agy")
            .directory("/custom/agy/brain")
            .directory(orca_sessions)
            .build(),
    );
    let installed_overridden = adapter.detect(&overridden).await.unwrap().unwrap();
    assert_eq!(
        installed_overridden.data_directories,
        vec!["/custom/agy/brain".to_string()]
    );
    assert!(
        !installed_overridden
            .details
            .contains_key(ANTIGRAVITY_ORCA_SESSIONS_KEY)
    );
}

#[test]
fn 解析官方usage输出包含主力与扩展模型分组并稳定排序() {
    let payload = json!({
        "status": "SUCCESS",
        "num_turns": 0,
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "window": "weekly",
                                "remaining_fraction": 0.868,
                                "reset_time": "2026-11-26T12:27:27Z"
                            },
                            {
                                "id": "gemini-5h",
                                "window": "5h",
                                "remaining_fraction": 0.533,
                                "reset_time": "2026-11-19T17:27:27Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            {
                                "id": "3p-weekly",
                                "window": "weekly",
                                "remaining_fraction": 1.0,
                                "reset_time": "2026-11-27T03:26:11Z"
                            },
                            {
                                "id": "3p-5h",
                                "window": "5h",
                                "remaining_fraction": 0.95,
                                "reset_time": "2026-11-20T08:26:11Z"
                            }
                        ]
                    },
                    {
                        "name": "Gemini 4 Argon",
                        "buckets": [
                            {
                                "id": "gemini-argon-wtu-weekly",
                                "window": "weekly",
                                "remaining_fraction": 1.0,
                                "reset_time": "2026-11-27T03:26:11Z"
                            }
                        ]
                    }
                ]
            }
        }
    })
    .to_string();

    // 容忍前置非 JSON 诊断日志行。
    let with_log = format!("warning: telemetry disabled\n{payload}\n");
    let reading = parse_antigravity_usage(&with_log, t("2026-11-19T14:20:00Z"))
        .expect("官方 JSON 应解析成功");
    assert_eq!(reading.windows.len(), 5);
    assert_eq!(reading.windows[0].id, "gemini-5h");
    assert_eq!(
        reading.windows[0].window_duration,
        Some(TimeDelta::hours(5))
    );
    assert_eq!(reading.windows[0].scope, QuotaScope::all());
    assert!((reading.windows[0].used_percent - 46.7).abs() < 1e-6);
    assert_eq!(
        reading.windows[0].resets_at,
        Some(t("2026-11-19T17:27:27Z"))
    );

    assert_eq!(reading.windows[1].id, "gemini-weekly");
    assert_eq!(reading.windows[1].window_duration, Some(TimeDelta::days(7)));
    assert_eq!(reading.windows[1].scope, QuotaScope::all());
    assert!((reading.windows[1].used_percent - 13.2).abs() < 1e-6);
    assert_eq!(
        reading.windows[1].resets_at,
        Some(t("2026-11-26T12:27:27Z"))
    );

    // 扩展模型分组排在通用主力窗口之后，按模型作用域保留。
    assert_eq!(reading.windows[2].id, "3p-5h");
    assert_eq!(
        reading.windows[2].scope,
        QuotaScope::model("claude-gpt", Some("Claude / GPT".to_string()))
    );
    assert!((reading.windows[2].used_percent - 5.0).abs() < 1e-6);

    assert_eq!(reading.windows[3].id, "3p-weekly");
    assert_eq!(
        reading.windows[3].scope,
        QuotaScope::model("claude-gpt", Some("Claude / GPT".to_string()))
    );

    assert_eq!(reading.windows[4].id, "gemini-argon-wtu-weekly");
    assert_eq!(
        reading.windows[4].scope,
        QuotaScope::model("gemini-4-argon", Some("Gemini 4 Argon".to_string()))
    );

    // 空分组 → 无可用套餐额度。
    let empty_groups = json!({
        "status": "SUCCESS",
        "command": { "name": "usage", "data": { "groups": [] } }
    })
    .to_string();
    assert_eq!(
        parse_antigravity_usage(&empty_groups, t("2026-11-19T14:20:00Z"))
            .unwrap_err()
            .kind,
        QuotaErrorKind::NoPlanQuota
    );

    // 失败状态分类。
    let not_logged =
        json!({ "status": "ERROR", "error": "User not authenticated, please sign in" }).to_string();
    assert_eq!(
        parse_antigravity_usage(&not_logged, t("2026-11-19T14:20:00Z"))
            .unwrap_err()
            .kind,
        QuotaErrorKind::NotLoggedIn
    );
    assert_eq!(
        parse_antigravity_usage("not-json", t("2026-11-19T14:20:00Z"))
            .unwrap_err()
            .kind,
        QuotaErrorKind::EngineFailed
    );

    // app_storage.json 邮箱提取。
    assert_eq!(
        parse_app_storage_email(r#"{"agy.onboarding.lastLoginUsername":"user@example.com"}"#),
        Some("user@example.com".to_string())
    );
    assert_eq!(parse_app_storage_email(r#"{"other":"x"}"#), None);
}

#[tokio::test]
async fn 额度能力调用agy_usage命令附加邮箱并正确映射错误与超时() {
    let agy_bin = "/home/user/.local/bin/agy";
    let app_storage = "/home/user/Library/Application Support/Antigravity/app_storage.json";
    let ok_json = json!({
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [{
                    "name": "Gemini Models",
                    "buckets": [
                        { "id": "gemini-5h", "window": "5h", "remaining_fraction": 0.8, "reset_time": "2026-11-19T19:00:00Z" },
                        { "id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.9, "reset_time": "2026-11-26T12:00:00Z" }
                    ]
                }]
            }
        }
    })
    .to_string();

    // 成功路径：校验命令行参数与邮箱附加。
    let ok_stdout = ok_json.clone();
    let platform_ok: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/user")
            .file(
                app_storage,
                r#"{"agy.onboarding.lastLoginUsername":"alice@example.com"}"#,
            )
            .script(
                agy_bin,
                Arc::new(move |args: &[String]| {
                    let expected: Vec<String> = AGY_USAGE_ARGUMENTS
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect();
                    assert_eq!(args, expected.as_slice());
                    ScriptedProcess::builder()
                        .stdout_lines(vec![ok_stdout.clone()])
                        .exit_code(0)
                        .build()
                }),
            )
            .build(),
    );
    let quota_ok = AntigravityQuota::new(platform_ok, agy_bin, fixed_clock())
        .with_app_storage_candidates(vec![app_storage.to_string()]);
    let reading = quota_ok.read().await.expect("应成功读取额度");
    assert_eq!(reading.windows.len(), 2);
    assert_eq!(reading.account_email.as_deref(), Some("alice@example.com"));
    assert_eq!(reading.account_id.as_deref(), Some("alice@example.com"));

    // 退出码 2（例如 API Key 模式或命令拒绝）→ NoPlanQuota。
    let platform_exit2: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .script(
                agy_bin,
                Arc::new(|_| {
                    ScriptedProcess::builder()
                        .stderr_lines(vec!["usage requires OAuth login".to_string()])
                        .exit_code(2)
                        .build()
                }),
            )
            .build(),
    );
    let err_exit2 = AntigravityQuota::new(platform_exit2, agy_bin, fixed_clock())
        .read()
        .await
        .unwrap_err();
    assert_eq!(err_exit2.kind, QuotaErrorKind::NoPlanQuota);

    // 未登录提示 → NotLoggedIn。
    let platform_unauth: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .script(
                agy_bin,
                Arc::new(|_| {
                    ScriptedProcess::builder()
                        .stderr_lines(vec!["Error: Not logged in. Please sign in.".to_string()])
                        .exit_code(1)
                        .build()
                }),
            )
            .build(),
    );
    let err_unauth = AntigravityQuota::new(platform_unauth, agy_bin, fixed_clock())
        .read()
        .await
        .unwrap_err();
    assert_eq!(err_unauth.kind, QuotaErrorKind::NotLoggedIn);

    // 挂死超时 → Timeout。
    let platform_timeout: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .script(agy_bin, Arc::new(|_| ScriptedProcess::builder().build()))
            .build(),
    );
    let err_timeout = AntigravityQuota::new(platform_timeout, agy_bin, fixed_clock())
        .with_timeout(Duration::from_millis(20))
        .read()
        .await
        .unwrap_err();
    assert_eq!(err_timeout.kind, QuotaErrorKind::Timeout);
}
