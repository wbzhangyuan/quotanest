//! 速度只匹配既有账本，不把会话重复快照当成新请求。
use chrono::{DateTime, Utc};
use quotanest_collector::usage_speed::UsageSpeedReader;
use quotanest_core::domain::UsageEvent;
use serde_json::{Value, json};
use std::fs;

fn line(seconds: i64, kind: &str, payload: Value) -> Value {
    json!({"timestamp":DateTime::<Utc>::from_timestamp(1_790_000_000 + seconds,0).unwrap().to_rfc3339(),"type":kind,"payload":payload})
}
fn context(seconds: i64) -> Value {
    line(seconds, "turn_context", json!({"model":"gpt-6.1-sol"}))
}
fn usage(seconds: i64, id: &str, output: u64) -> Value {
    line(
        seconds,
        "token_usage_record",
        json!({"response_id":id,"usage":{"input_tokens":1000,"output_tokens":output}}),
    )
}
fn model(seconds: i64) -> Value {
    line(
        seconds,
        "response_item",
        json!({"type":"message","role":"assistant"}),
    )
}
fn event(path: &str, vendor: &str, key: &str, seconds: i64, output: u64) -> UsageEvent {
    UsageEvent {
        source: path.into(),
        vendor: vendor.into(),
        key: key.into(),
        session_id: None,
        at: DateTime::from_timestamp(1_790_000_000 + seconds, 0).unwrap(),
        model: "gpt-6.1-sol".into(),
        input: 1000,
        output,
        cache_read: 0,
        cache_write: 0,
    }
}
fn write(path: &std::path::Path, lines: &[Value]) {
    fs::write(
        path,
        lines.iter().map(|v| format!("{v}\n")).collect::<String>(),
    )
    .unwrap();
}

#[test]
fn modern_usage_matches_ledger_and_ignores_fallback_and_unbooked_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(
        &path,
        &[
            context(0),
            model(1),
            usage(2, "a", 500),
            line(
                2,
                "event_msg",
                json!({"type":"token_count","info":{"last_token_usage":{"input_tokens":1000,"output_tokens":500}}}),
            ),
            context(3),
            model(4),
            usage(5, "not-booked", 900),
        ],
    );
    let booked = event(path.to_str().unwrap(), "codex", "r:a", 2, 500);
    let mut reader = UsageSpeedReader::default();
    let result = reader.read(std::slice::from_ref(&booked));
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].output, 500);
    assert_eq!(result[0].duration_ms, 2000);
    assert_eq!(result[0].samples, 1);
    assert_eq!(
        reader.read(&[booked])[0].duration_ms,
        2000,
        "缓存读取不增加样本"
    );
}
#[test]
fn response_start_is_latched_before_midstream_developer_message() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(
        &path,
        &[
            context(0),
            model(1),
            line(
                3,
                "response_item",
                json!({"type":"message","role":"developer"}),
            ),
            model(4),
            usage(5, "a", 500),
        ],
    );
    let result =
        UsageSpeedReader::default().read(&[event(path.to_str().unwrap(), "codex", "r:a", 5, 500)]);
    assert_eq!(result[0].duration_ms, 5000);
}
#[test]
fn short_output_invalid_duration_or_mismatched_final_snapshot_has_no_speed() {
    for (seconds, actual, booked) in [
        (2, 199, 199),
        (0, 500, 500),
        (3601, 500, 500),
        (2, 500, 600),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        write(&path, &[context(0), model(0), usage(seconds, "a", actual)]);
        assert!(
            UsageSpeedReader::default()
                .read(&[event(
                    path.to_str().unwrap(),
                    "codex",
                    "r:a",
                    seconds,
                    booked
                )])
                .is_empty()
        );
    }
}
#[test]
fn interruption_resets_the_previous_response_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(
        &path,
        &[
            context(0),
            model(1),
            line(90, "event_msg", json!({"type":"turn_aborted"})),
            line(100, "event_msg", json!({"type":"task_started"})),
            model(101),
            usage(102, "a", 500),
        ],
    );
    let result = UsageSpeedReader::default().read(&[event(
        path.to_str().unwrap(),
        "codex",
        "r:a",
        102,
        500,
    )]);
    assert_eq!(result[0].duration_ms, 2000);
}
#[test]
fn file_rewrite_replaces_snapshot_and_missing_source_does_not_keep_stale_speed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(&path, &[context(0), model(1), usage(2, "a", 500)]);
    let mut reader = UsageSpeedReader::default();
    let booked = event(path.to_str().unwrap(), "codex", "r:a", 2, 500);
    assert_eq!(reader.read(std::slice::from_ref(&booked))[0].output, 500);
    let original = fs::metadata(&path).unwrap();
    write(&path, &[context(0), model(1), usage(3, "a", 700)]);
    // 等长重写靠 mtime 失效，测试不依赖两次紧邻写入能否跨过文件系统的时钟粒度。
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(original.modified().unwrap() + std::time::Duration::from_secs(2))
        .unwrap();
    assert_eq!(file.metadata().unwrap().len(), original.len());
    drop(file);
    assert!(reader.read(&[booked]).is_empty());
    let updated = event(path.to_str().unwrap(), "codex", "r:a", 3, 700);
    assert_eq!(
        reader.read(std::slice::from_ref(&updated))[0].duration_ms,
        3000
    );
    // 重命名模拟清理来源文件，避免测试额外发出删除命令。
    fs::rename(&path, dir.path().join("gone.jsonl")).unwrap();
    assert!(reader.read(&[updated]).is_empty());
}
fn claude(
    seconds: i64,
    uuid: &str,
    parent: &str,
    index: u64,
    output: u64,
    complete: bool,
) -> Value {
    let mut value = line(seconds, "assistant", Value::Null);
    value.as_object_mut().unwrap().remove("payload");
    value["uuid"] = json!(uuid);
    value["parentUuid"] = json!(parent);
    value["apiBlockIndex"] = json!(index);
    value["message"] = json!({"id":"msg-a","model":"claude-sonnet-5","usage":{"input_tokens":1000,"output_tokens":output},"stop_reason":if complete {Some("end_turn")} else {None}});
    value
}
#[test]
fn claude_uses_first_block_parent_skips_attachments_and_final_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let mut user = line(0, "user", Value::Null);
    user["uuid"] = json!("user-a");
    let mut attachment = line(1, "attachment", Value::Null);
    attachment["uuid"] = json!("attach-a");
    attachment["parentUuid"] = json!("user-a");
    write(
        &path,
        &[
            user,
            attachment,
            claude(2, "partial", "attach-a", 0, 100, false),
            claude(4, "final", "partial", 1, 500, true),
        ],
    );
    let result = UsageSpeedReader::default().read(&[event(
        path.to_str().unwrap(),
        "claude",
        "m:msg-a",
        4,
        500,
    )]);
    assert_eq!(result[0].duration_ms, 4000);
    assert_eq!(result[0].output, 500);
    assert_eq!(result[0].samples, 1);
}
#[test]
fn claude_missing_parent_nonfirst_block_or_incomplete_response_is_unknown() {
    for (index, complete) in [(0, true), (1, true), (0, false)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        write(
            &path,
            &[claude(2, "final", "missing", index, 500, complete)],
        );
        assert!(
            UsageSpeedReader::default()
                .read(&[event(path.to_str().unwrap(), "claude", "m:msg-a", 2, 500)])
                .is_empty()
        );
    }
}

#[test]
fn legacy_counter_immediately_after_tool_result_excludes_tool_execution_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let mut count = line(
        60,
        "event_msg",
        json!({"type":"token_count","info":{"last_token_usage":{"input_tokens":1000,"output_tokens":500}}}),
    );
    count["ordinal"] = json!(42);
    write(
        &path,
        &[
            context(0),
            model(2),
            line(60, "response_item", json!({"type":"function_call_output"})),
            count,
        ],
    );
    let key = format!("c:{}:42", path.to_str().unwrap());
    let result =
        UsageSpeedReader::default().read(&[event(path.to_str().unwrap(), "codex", &key, 60, 500)]);
    assert_eq!(result[0].duration_ms, 2000, "60 秒工具执行不计入请求估算");
}
#[test]
fn minimum_output_and_duration_are_inclusive_and_oversized_source_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(&path, &[context(0), model(0), usage(1, "a", 200)]);
    let booked = event(path.to_str().unwrap(), "codex", "r:a", 1, 200);
    let mut reader = UsageSpeedReader::default();
    assert_eq!(
        reader.read(std::slice::from_ref(&booked))[0].duration_ms,
        1000
    );
    fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(64 * 1024 * 1024 + 1)
        .unwrap();
    assert!(reader.read(&[booked]).is_empty());
}

#[test]
fn rate_limit_only_counter_does_not_reset_an_active_response() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    write(
        &path,
        &[
            context(0),
            model(1),
            line(
                3,
                "event_msg",
                json!({"type":"token_count","info":null,"rate_limits":{}}),
            ),
            model(4),
            usage(5, "a", 500),
        ],
    );
    let result =
        UsageSpeedReader::default().read(&[event(path.to_str().unwrap(), "codex", "r:a", 5, 500)]);
    assert_eq!(result[0].duration_ms, 5000);
}

#[test]
fn fallback_before_modern_usage_does_not_reset_the_modern_response_timer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let count = |seconds| {
        line(
            seconds,
            "event_msg",
            json!({
                "type":"token_count", "info":{"last_token_usage":{"input_tokens":1000,"output_tokens":500}}
            }),
        )
    };
    write(
        &path,
        &[
            context(0),
            model(1),
            count(2),
            usage(2, "a", 500),
            context(3),
            model(4),
            count(5),
            usage(5, "b", 500),
        ],
    );
    let result = UsageSpeedReader::default().read(&[
        event(path.to_str().unwrap(), "codex", "r:a", 2, 500),
        event(path.to_str().unwrap(), "codex", "r:b", 5, 500),
    ]);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].samples, 2);
    assert_eq!(result[0].duration_ms, 4000);
    assert_eq!(result[0].output, 1000);
}

#[test]
fn antigravity_measures_tool_calling_planner_responses_and_skips_user_wait() {
    let dir = tempfile::tempdir().unwrap();
    let logs = dir.path().join("conv-agy/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let path = logs.join("transcript.jsonl");
    let ts = |seconds: i64| {
        DateTime::<Utc>::from_timestamp(1_790_000_000 + seconds, 0)
            .unwrap()
            .to_rfc3339()
    };
    write(
        &path,
        &[
            json!({"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":ts(0),"content":"hi"}),
            // 正常带 tool_calls 且紧接 GENERIC：耗时 5s，输出 500 → 100 tok/s。
            json!({"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":ts(0),"model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":500,"tool_calls":[{"name":"read_file"}]}),
            json!({"step_index":2,"type":"GENERIC","status":"DONE","created_at":ts(5)}),
            // 终轮回复无 tool_calls 且紧接 USER_INPUT（含用户等待 60s）→ 不计入速度样本。
            json!({"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","created_at":ts(6),"model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":800,"content":"done"}),
            json!({"step_index":4,"type":"USER_INPUT","status":"DONE","created_at":ts(66),"content":"next"}),
            // 输出不足 200 → 不计入速度样本。
            json!({"step_index":5,"type":"PLANNER_RESPONSE","status":"DONE","created_at":ts(66),"model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":150,"tool_calls":[{"name":"run_command"}]}),
            json!({"step_index":6,"type":"GENERIC","status":"DONE","created_at":ts(70)}),
            // 第二条合格样本：耗时 10s，输出 1000。
            json!({"step_index":7,"type":"PLANNER_RESPONSE","status":"DONE","created_at":ts(72),"model":"gemini-4-neon-high","input_tokens":1000,"output_tokens":1000,"tool_calls":[{"name":"edit_file"}]}),
            json!({"step_index":8,"type":"GENERIC","status":"DONE","created_at":ts(82)}),
        ],
    );
    let source = path.to_str().unwrap();
    let agy_event = |step: u64, seconds: i64, output: u64| UsageEvent {
        source: source.into(),
        vendor: "antigravity".into(),
        key: format!("s:conv-agy:{step}"),
        session_id: Some("conv-agy".into()),
        at: DateTime::from_timestamp(1_790_000_000 + seconds, 0).unwrap(),
        model: "gemini-4-neon-high".into(),
        input: 1000,
        output,
        cache_read: 0,
        cache_write: 0,
    };
    let result = UsageSpeedReader::default().read(&[
        agy_event(1, 0, 500),
        agy_event(3, 6, 800),
        agy_event(5, 66, 150),
        agy_event(7, 72, 1000),
    ]);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].vendor, "antigravity");
    assert_eq!(result[0].model, "gemini-4-neon-high");
    assert_eq!(result[0].samples, 2);
    assert_eq!(result[0].output, 1500);
    assert_eq!(result[0].duration_ms, 15_000);
}
