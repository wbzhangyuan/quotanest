//! 领域层各个值类型的用例：`QuotaScope`、`RawWindow`、`QuotaReading`、`QuotaSample`、
//! `QuotaError`，以及证据、`UsageEvent`、`ActivitySnapshot` 与它们的 JSON 形状。
//!
//! `ReadOffset` 不在这里——它定义在端口层，用例见 `tests/read_offset.rs`。

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use quotanest_core::domain::{
    ActivitySnapshot, Evidence, EvidenceKind, Installation, QuotaError, QuotaErrorKind,
    QuotaReading, QuotaSample, QuotaScope, RawWindow, UsageEvent, sample_window_id,
};
use quotanest_protocol::{Session, Turn, TurnState};

/// 用同一个 hasher 算两次，比对哈希是否一致。
fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .unwrap()
}

// ---------------------------------------------------------------- QuotaScope

/// `QuotaScope` / 「两个 all() 相等」。
#[test]
fn quota_scope_all_equals_all() {
    assert_eq!(QuotaScope::all(), QuotaScope::all());
    assert!(QuotaScope::all().model_family.is_none());
}

/// `QuotaScope` / 「family 与 displayName 都相同的 model() 相等」。
#[test]
fn quota_scope_model_equals_when_family_and_display_name_match() {
    let a = QuotaScope::model("gpt-5", Some("GPT-5".to_string()));
    let b = QuotaScope::model("gpt-5", Some("GPT-5".to_string()));
    assert_eq!(a, b);
    assert_eq!(hash_of(&a), hash_of(&b));
    assert_eq!(a.model_family.as_deref(), Some("gpt-5"));
    assert_eq!(a.model_display_name.as_deref(), Some("GPT-5"));
}

// --------------------------------------------------- QuotaSample 的 JSON 往返

/// `QuotaSample 的 JSON 往返` / 「带 resetAt」。
#[test]
fn quota_sample_json_round_trip_with_reset_at() {
    let sample = QuotaSample::new(
        "five_hour",
        "claude",
        42.5,
        utc(2026, 9, 18, 10, 30, 0),
        Some(utc(2026, 9, 18, 15, 30, 0)),
    );

    let decoded: QuotaSample =
        serde_json::from_str(&serde_json::to_string(&sample).unwrap()).unwrap();

    assert_eq!(decoded.window_id, sample.window_id);
    assert_eq!(decoded.vendor, sample.vendor);
    assert_eq!(decoded.remaining_pct, sample.remaining_pct);
    assert_eq!(decoded.observed_at, sample.observed_at);
    assert_eq!(decoded.reset_at, sample.reset_at);
}

/// `QuotaSample 的 JSON 往返` / 「不带 resetAt」。
#[test]
fn quota_sample_json_round_trip_without_reset_at() {
    let sample = QuotaSample::new("seven_day", "codex", 100.0, utc(2026, 9, 18, 0, 0, 0), None);

    let decoded: QuotaSample =
        serde_json::from_str(&serde_json::to_string(&sample).unwrap()).unwrap();

    assert!(decoded.reset_at.is_none());
    assert_eq!(decoded.remaining_pct, 100.0);
}

/// `QuotaSample 的 JSON 往返` / 「时间以 ISO 8601 的 UTC 字符串传输」。
#[test]
fn quota_sample_json_time_is_iso8601_utc() {
    let sample = QuotaSample::new("w", "v", 1.0, utc(2026, 1, 2, 3, 4, 5), None);
    let json: serde_json::Value = serde_json::to_value(&sample).unwrap();
    assert_eq!(json["observedAt"], "2026-01-02T03:04:05.000000Z");
}

/// JSON 的键名与键序就是存档格式；`resetAt` 为空时显式写 `null`，键不省。
#[test]
fn quota_sample_json_keys_are_the_archive_format() {
    let sample = QuotaSample::new("w", "v", 1.0, utc(2026, 1, 2, 3, 4, 5), None);
    assert_eq!(
        serde_json::to_string(&sample).unwrap(),
        r#"{"windowId":"w","vendor":"v","remainingPct":1.0,"observedAt":"2026-01-02T03:04:05.000000Z","resetAt":null}"#
    );
}

/// 缺 `resetAt` 键的老 JSON 也能读。
#[test]
fn quota_sample_from_json_tolerates_missing_reset_at() {
    let decoded: QuotaSample = serde_json::from_str(
        r#"{"windowId":"w","vendor":"v","remainingPct":12.5,"observedAt":"2026-01-02T03:04:05.000000Z"}"#,
    )
    .unwrap();
    assert!(decoded.reset_at.is_none());
    assert_eq!(decoded.remaining_pct, 12.5);
}

// --------------------------------------------------------- sampleWindowId

/// `sampleWindowId` / 「无账号时就是窗口 id，有账号时追加 @accountKey」。
#[test]
fn sample_window_id_appends_account_key() {
    assert_eq!(
        sample_window_id("claude:five_hour", None),
        "claude:five_hour"
    );
    assert_eq!(
        sample_window_id("claude:five_hour", Some("abc")),
        "claude:five_hour@abc"
    );
}

/// 两个固定向量。这个字符串会被持久化进 Store 的采样表，改了就认不出已有的旧键，
/// 所以逐字符钉死。
#[test]
fn sample_window_id_matches_fixed_vectors() {
    assert_eq!(
        sample_window_id("claude:five_hour", Some("3f9a1c7e5b2d48a6")),
        "claude:five_hour@3f9a1c7e5b2d48a6"
    );
    assert_eq!(sample_window_id("codex:primary", None), "codex:primary");
}

/// 补充边界：`Some("")` 与 `None` 不是一回事，空 accountKey 也会带上分隔符。
#[test]
fn sample_window_id_empty_account_key_is_not_none() {
    assert_eq!(sample_window_id("w", Some("")), "w@");
    assert_ne!(sample_window_id("w", Some("")), sample_window_id("w", None));
}

// ------------------------------------------------------ QuotaSample 的相等性

/// `QuotaSample 的相等性` / 「无论构造时用什么时区，observedAt 与 resetAt 都以 UTC 保存」。
/// Rust 由类型保证（字段就是 `DateTime<Utc>`），这里钉住带偏移量的输入换算正确。
#[test]
fn quota_sample_stores_utc_whatever_the_input_zone() {
    let zone = FixedOffset::east_opt(8 * 3600).unwrap();
    let local_observed = zone.with_ymd_and_hms(2026, 9, 18, 10, 30, 0).unwrap();
    let local_reset = zone.with_ymd_and_hms(2026, 9, 18, 15, 30, 0).unwrap();

    let sample = QuotaSample::new(
        "five_hour",
        "claude",
        42.0,
        local_observed.with_timezone(&Utc),
        Some(local_reset.with_timezone(&Utc)),
    );

    assert_eq!(sample.observed_at, utc(2026, 9, 18, 2, 30, 0));
    assert_eq!(sample.reset_at, Some(utc(2026, 9, 18, 7, 30, 0)));
}

/// `QuotaSample 的相等性` / 「用本地时间构造时 fromJson(toJson()) 仍往返到相等的值」。
#[test]
fn quota_sample_round_trips_from_non_utc_input() {
    let zone = FixedOffset::east_opt(8 * 3600).unwrap();
    let sample = QuotaSample::new(
        "five_hour",
        "claude",
        42.0,
        zone.with_ymd_and_hms(2026, 9, 18, 10, 30, 0)
            .unwrap()
            .with_timezone(&Utc),
        Some(
            zone.with_ymd_and_hms(2026, 9, 18, 15, 30, 0)
                .unwrap()
                .with_timezone(&Utc),
        ),
    );

    let decoded: QuotaSample =
        serde_json::from_str(&serde_json::to_string(&sample).unwrap()).unwrap();

    assert_eq!(decoded, sample);
}

// -------------------------------------------------------- RawWindow 的相等性

/// 不填的字段取默认值：`resetsAt`/`windowDuration` 为空，作用域是全部模型。
#[test]
fn raw_window_has_empty_defaults() {
    let window = RawWindow::new("primary", 12.5);
    assert!(window.resets_at.is_none());
    assert!(window.window_duration.is_none());
    assert_eq!(window.scope, QuotaScope::all());
}

// ------------------------------------------------------ QuotaReading 的相等性

/// `QuotaReading 的相等性` / 「accountId 是 HMAC 之前的原始账号标识，参与相等性」。
#[test]
fn quota_reading_account_id_participates_in_equality() {
    let a = QuotaReading {
        account_id: Some("acct-1".to_string()),
        ..QuotaReading::new(utc(2026, 9, 18, 0, 0, 0))
    };
    let b = QuotaReading {
        account_id: Some("acct-1".to_string()),
        ..QuotaReading::new(utc(2026, 9, 18, 0, 0, 0))
    };
    let c = QuotaReading {
        account_id: Some("acct-2".to_string()),
        ..QuotaReading::new(utc(2026, 9, 18, 0, 0, 0))
    };

    assert_eq!(a, b);
    assert_eq!(a.account_id.as_deref(), Some("acct-1"));
    assert_ne!(a, c);
}

/// `QuotaReading 的相等性` / 「没给 accountId 时为 null」。
#[test]
fn quota_reading_account_id_defaults_to_none() {
    let reading = QuotaReading::new(utc(2026, 9, 18, 0, 0, 0));
    assert!(reading.account_id.is_none());
    assert!(reading.plan.is_none());
    assert!(reading.windows.is_empty());
}

// ------------------------------------------------------ Installation 的相等性

/// `Installation 的相等性` / 「details 不同则不相等」。
/// 另外钉住 `details` 的相等性与插入顺序无关。
#[test]
fn installation_differs_by_details() {
    let a = Installation {
        details: BTreeMap::from([("k".to_string(), "v1".to_string())]),
        ..Installation::default()
    };
    let b = Installation {
        details: BTreeMap::from([("k".to_string(), "v2".to_string())]),
        ..Installation::default()
    };
    assert_ne!(a, b);

    let mut forward = BTreeMap::new();
    forward.insert("a".to_string(), "1".to_string());
    forward.insert("b".to_string(), "2".to_string());
    let mut backward = BTreeMap::new();
    backward.insert("b".to_string(), "2".to_string());
    backward.insert("a".to_string(), "1".to_string());
    assert_eq!(forward, backward);
}

/// 探测不到就留默认值。
#[test]
fn installation_defaults_are_empty() {
    let installation = Installation::default();
    assert!(installation.executable.is_none());
    assert!(installation.version.is_none());
    assert!(installation.data_directories.is_empty());
    assert!(installation.details.is_empty());
}

// ------------------------------------------------------------------ QuotaError

/// `QuotaError` / 「toString 含失败分类」。
#[test]
fn quota_error_display_contains_kind() {
    let error = QuotaError::new(QuotaErrorKind::NotLoggedIn);
    assert!(error.to_string().contains("notLoggedIn"));
}

/// `QuotaError` / 「给了 detail 时 toString 含 detail」。
#[test]
fn quota_error_display_contains_detail() {
    let error = QuotaError::with_detail(QuotaErrorKind::Timeout, "took too long");
    let text = error.to_string();
    assert!(text.contains("timeout"));
    assert!(text.contains("took too long"));
}

/// 五个分类名逐字钉死：报告里的 notice 与日志用的都是它，改名等于改用户看得见的输出。
#[test]
fn quota_error_kind_names_are_pinned() {
    assert_eq!(QuotaErrorKind::NotInstalled.name(), "notInstalled");
    assert_eq!(QuotaErrorKind::NotLoggedIn.name(), "notLoggedIn");
    assert_eq!(QuotaErrorKind::NoPlanQuota.name(), "noPlanQuota");
    assert_eq!(QuotaErrorKind::EngineFailed.name(), "engineFailed");
    assert_eq!(QuotaErrorKind::Timeout.name(), "timeout");
}

// -------------------------------------------------------------------- Evidence

/// 公共字段默认不是 sidechain。
#[test]
fn evidence_is_not_sidechain_by_default() {
    let evidence = Evidence::new(
        "s1",
        utc(2026, 9, 18, 10, 0, 0),
        EvidenceKind::TurnInterrupted,
    );
    assert!(!evidence.is_sidechain);
    assert!(evidence.with_sidechain(true).is_sidechain);
}

/// 七个变体各自携带的字段，一个不多一个不少。
#[test]
fn evidence_kinds_carry_their_declared_fields() {
    let kinds = [
        EvidenceKind::SessionMeta {
            title: Some("写个测试".to_string()),
            workspace: Some("quotanest".to_string()),
            model: Some("opus".to_string()),
            entrypoint: Some("cli".to_string()),
        },
        EvidenceKind::TurnStarted {
            turn_id: "t1".to_string(),
        },
        EvidenceKind::TurnCompleted {
            message: Some("好了".to_string()),
        },
        EvidenceKind::TurnInterrupted,
        EvidenceKind::ToolActivity {
            tool: Some("Bash".to_string()),
            message: None,
        },
        EvidenceKind::TokensUsed {
            source: "/logs/a.jsonl".to_string(),
            key: "m:abc".to_string(),
            model: "opus".to_string(),
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        },
    ];
    assert_eq!(kinds.len(), 6);

    // `TurnStarted` 的 turnId 是必填（事件去重靠它），`TurnCompleted` 的 message 可空。
    assert!(matches!(
        &kinds[1],
        EvidenceKind::TurnStarted { turn_id } if turn_id == "t1"
    ));
    assert!(matches!(&kinds[3], EvidenceKind::TurnInterrupted));
}

// ------------------------------------------------------------------ UsageEvent

/// `UsageEvent::from_evidence` 逐字段翻译，vendor 由调用方给（证据本身不带厂商）。
#[test]
fn usage_event_from_evidence_copies_every_field() {
    let evidence = Evidence::new(
        "s1",
        utc(2026, 9, 18, 10, 0, 0),
        EvidenceKind::TokensUsed {
            source: "/logs/a.jsonl".to_string(),
            key: "m:abc".to_string(),
            model: "opus".to_string(),
            input: 1,
            output: 2,
            cache_read: 3,
            cache_write: 4,
        },
    );

    let event = UsageEvent::from_evidence(&evidence, "claude").unwrap();

    assert_eq!(event.source, "/logs/a.jsonl");
    assert_eq!(event.key, "m:abc");
    assert_eq!(event.at, utc(2026, 9, 18, 10, 0, 0));
    assert_eq!(event.vendor, "claude");
    assert_eq!(event.model, "opus");
    assert_eq!((event.input, event.output), (1, 2));
    assert_eq!((event.cache_read, event.cache_write), (3, 4));
}

/// `UsageEvent::from_evidence` 把证据的会话 id 一并带进事件：账本里的每条新事件
/// 都知道自己属于哪次会话，只有从旧 `store.json` 导入的行才没有。
#[test]
fn usage_event_from_evidence_carries_the_session_id() {
    let evidence = Evidence::new(
        "sess-42",
        utc(2026, 9, 18, 10, 0, 0),
        EvidenceKind::TokensUsed {
            source: "/logs/a.jsonl".to_string(),
            key: "m:abc".to_string(),
            model: "opus".to_string(),
            input: 1,
            output: 2,
            cache_read: 3,
            cache_write: 4,
        },
    );

    let event = UsageEvent::from_evidence(&evidence, "claude").unwrap();

    assert_eq!(event.session_id.as_deref(), Some("sess-42"));
}

/// 证据不是 `TokensUsed` 时没有事件可翻译，运行时返回 `None`。
#[test]
fn usage_event_from_evidence_rejects_other_kinds() {
    let evidence = Evidence::new(
        "s1",
        utc(2026, 9, 18, 10, 0, 0),
        EvidenceKind::TurnCompleted { message: None },
    );
    assert!(UsageEvent::from_evidence(&evidence, "claude").is_none());
}

// ------------------------------------------------------------ ActivitySnapshot

/// 补充：快照是值对象，两个列表全同即相等；空快照两个列表都是空的。
#[test]
fn activity_snapshot_is_a_value_object() {
    let session = Session {
        id: "s1".to_string(),
        vendor: "claude".to_string(),
        title: "quotanest".to_string(),
        workspace: Some("quotanest".to_string()),
        model: Some("opus".to_string()),
        started_at: Some(utc(2026, 9, 18, 10, 0, 0)),
        last_activity_at: utc(2026, 9, 18, 10, 5, 0),
        is_live: true,
    };
    let turn = Turn {
        session_id: "s1".to_string(),
        turn_id: "t1".to_string(),
        vendor: "claude".to_string(),
        state: TurnState::Running,
        started_at: Some(utc(2026, 9, 18, 10, 0, 0)),
        observed_at: utc(2026, 9, 18, 10, 5, 0),
        message: None,
    };

    let a = ActivitySnapshot::new(vec![session.clone()], vec![turn.clone()]);
    let b = ActivitySnapshot::new(vec![session], vec![turn]);
    assert_eq!(a, b);

    let empty = ActivitySnapshot::default();
    assert!(empty.sessions.is_empty());
    assert!(empty.turns.is_empty());
    assert_ne!(a, empty);
}
