//! 契约里那八条死规矩，每条都在这里钉一颗钉子；另外覆盖常量与派生方法。
//!
//! 夹具比对（`golden.rs`）钉住"输出长什么样"，这里钉住"为什么必须是这样"，
//! 免得日后有人顺手加个 `skip_serializing_if` 就把兼容性弄丢了。

use std::collections::BTreeMap;

use chrono::{TimeDelta, TimeZone, Timelike, Utc};
use quotanest_protocol::datetime;
use quotanest_protocol::{
    AccountInfo, Beacon, HudEvent, HudEventKind, Message, Protocol, QuotaWindow, Session,
    TokenBucket, TokenDelta, Turn, TurnState, UsageReport, VersionTag,
};

fn at(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .unwrap()
}

/// 造一个带亚秒的时间，毫秒与微秒分开给，好让下面的位数表一眼看出测的是哪一档。
fn at_sub(second: u32, millis: u32, micros: u32) -> chrono::DateTime<Utc> {
    at(2026, 9, 19, 5, 54, second)
        .with_nanosecond(millis * 1_000_000 + micros * 1_000)
        .unwrap()
}

/// 一个所有可选字段都是 `None` 的额度窗口。
fn bare_quota() -> QuotaWindow {
    QuotaWindow {
        id: "codex:primary".into(),
        vendor: "codex".into(),
        label: "主窗口".into(),
        remaining_pct: 0.0,
        observed_at: at(2026, 9, 19, 5, 53, 10),
        reset_at: None,
        window_duration: None,
        account_key: None,
        model_family: None,
    }
}

// ── 规矩 1：可选字段一律显式写 null ────────────────────────────────────────

#[test]
fn rule1_optional_fields_are_serialized_as_explicit_null() {
    let json = serde_json::to_string(&bare_quota()).unwrap();
    assert_eq!(
        json,
        r#"{"id":"codex:primary","vendor":"codex","label":"主窗口","remainingPct":0.0,"observedAt":"2026-09-19T05:53:10.000000Z","resetAt":null,"windowDurationSeconds":null,"accountKey":null,"modelFamily":null}"#
    );
}

#[test]
fn rule1_null_keys_are_present_on_every_model_with_optionals() {
    let account = AccountInfo {
        vendor: "codex".into(),
        key: "a1".into(),
        plan: None,
        email: None,
        observed_at: at(2026, 9, 19, 5, 53, 10),
        is_current: true,
    };
    let json = serde_json::to_string(&account).unwrap();
    for key in [r#""plan":null"#, r#""email":null"#] {
        assert!(json.contains(key), "缺少 {key}：{json}");
    }

    let session = Session {
        id: "s".into(),
        vendor: "codex".into(),
        title: "无标题".into(),
        workspace: None,
        model: None,
        started_at: None,
        last_activity_at: at(2026, 9, 19, 3, 20, 0),
        is_live: false,
    };
    let json = serde_json::to_string(&session).unwrap();
    for key in [
        r#""workspace":null"#,
        r#""model":null"#,
        r#""startedAt":null"#,
    ] {
        assert!(json.contains(key), "缺少 {key}：{json}");
    }

    let turn = Turn {
        session_id: "s".into(),
        turn_id: "turn-0001".into(),
        vendor: "codex".into(),
        state: TurnState::Completed,
        started_at: None,
        observed_at: at(2026, 9, 19, 3, 20, 0),
        message: None,
    };
    let json = serde_json::to_string(&turn).unwrap();
    assert!(json.contains(r#""startedAt":null"#), "{json}");
    assert!(json.contains(r#""message":null"#), "{json}");

    let event = HudEvent {
        kind: HudEventKind::QuotaExhausted,
        vendor: "codex".into(),
        at: at(2026, 9, 19, 5, 53, 10),
        title: "额度耗尽".into(),
        body: None,
        session_id: None,
    };
    let json = serde_json::to_string(&event).unwrap();
    assert!(json.contains(r#""body":null"#), "{json}");
    assert!(json.contains(r#""sessionId":null"#), "{json}");
}

// ── 规矩 2：时间是 `2026-09-19T05:54:34.000000Z` 这一种形状 ──────────────────
//
// 小数**恒为六位**（微秒）。写只有这一种形状；读尽量宽容，多于六位直接截断。
// 下面两张表逐行钉死这条规则。

#[test]
fn rule2_datetime_serializes_with_trailing_z() {
    let report = UsageReport::empty(at(2026, 9, 19, 5, 54, 34));
    let json = serde_json::to_string(&report).unwrap();
    assert!(
        json.contains(r#""generatedAt":"2026-09-19T05:54:34.000000Z""#),
        "{json}"
    );
    // chrono 默认的 RFC 3339 会写成 +00:00，那是不合规的。
    assert!(!json.contains("+00:00"), "{json}");
}

#[test]
fn rule2_datetime_deserialize_accepts_offsets_and_missing_millis() {
    let canonical = at(2026, 9, 19, 5, 54, 34);
    for text in [
        "2026-09-19T05:54:34.000Z",
        "2026-09-19T05:54:34Z",
        "2026-09-19T13:54:34+08:00",
        "2026-09-19T05:54:34.000000Z",
        "2026-09-19T05:54:34",
    ] {
        assert_eq!(datetime::parse(text).unwrap(), canonical, "解析不了 {text}");
    }
    assert!(datetime::parse("昨天下午").is_err());
}

#[test]
fn rule2_sub_microsecond_precision_is_truncated_on_the_wire() {
    // 线协议到微秒为止；更细的部分写出去时被截断，
    // 不是四舍五入——`…789` 不会把第六位进成 7。
    let precise = Utc.timestamp_nanos(1_789_300_474_123_456_789);
    assert_eq!(datetime::format(&precise), "2026-09-13T11:54:34.123456Z");
}

/// 格式化表：小数恒六位，尾零不省。
#[test]
fn rule2_datetime_format_uses_six_fraction_digits() {
    for (value, expected) in [
        (at_sub(34, 0, 0), "2026-09-19T05:54:34.000000Z"),
        (at_sub(34, 583, 0), "2026-09-19T05:54:34.583000Z"),
        (at_sub(34, 583, 134), "2026-09-19T05:54:34.583134Z"),
        (at_sub(34, 583, 100), "2026-09-19T05:54:34.583100Z"),
        (at_sub(34, 0, 7), "2026-09-19T05:54:34.000007Z"),
    ] {
        assert_eq!(datetime::format(&value), expected);
    }
}

/// 小数位数**恒为 6**，别的宽度一律不该出现：微秒为 0 也写满六位，
/// 不按数值缩短。
#[test]
fn rule2_datetime_format_never_emits_other_fraction_widths() {
    for nanos in [
        0,
        1,
        999,
        1_000,
        999_999,
        1_000_000,
        100_000_000,
        583_134_000,
        999_999_999,
    ] {
        let text = datetime::format(&at(2026, 9, 19, 5, 54, 34).with_nanosecond(nanos).unwrap());
        let fraction = text
            .rsplit_once('.')
            .map(|(_, rest)| rest.trim_end_matches('Z'))
            .unwrap_or_default();
        assert_eq!(
            fraction.len(),
            6,
            "{nanos} ns 写成了 {text}，小数 {} 位",
            fraction.len()
        );
    }
}

/// 闰秒照写 `23:59:60`，小数同样六位。
///
/// chrono 把闰秒表示成「秒仍记 59、纳秒进到第二个 10^9」，`format` 依赖
/// `SecondsFormat::Micros` 认得这种值；这是格式化里唯一的特殊分支，单独钉住。
#[test]
fn rule2_datetime_format_writes_leap_seconds() {
    let leap = at(2016, 12, 31, 23, 59, 59)
        .with_nanosecond(1_000_123_000)
        .unwrap();
    assert_eq!(datetime::format(&leap), "2016-12-31T23:59:60.000123Z");

    let leap_half = at(2016, 12, 31, 23, 59, 59)
        .with_nanosecond(1_500_000_000)
        .unwrap();
    assert_eq!(datetime::format(&leap_half), "2016-12-31T23:59:60.500000Z");
}

/// 解析表：超过六位直接截断，一两位补零。
///
/// **断言的是解析出来的「值」，不是它渲染成什么样。** 只断言 `format(parse(x))`
/// 看不出 `parse` 有没有截断，因为 `format` 自己也会截到微秒。
/// `parse` 截断的真实作用是让 `DateTime` 的**相等比较**成立
/// （配方层用 `==` 比文件 mtime 判断「变没变」），渲染相同不代表值相同：
///
/// ```text
/// parse("…60.123456789Z")   截断版 ns=1123456000   未截断版 ns=1123456789
///                           两者 format 都是 …60.123456Z
/// ```
#[test]
fn rule2_datetime_parse_truncates_to_microseconds() {
    for (text, expected_nanos, expected_text) in [
        (
            "2026-09-13T11:54:34.123456789Z",
            123_456_000,
            "2026-09-13T11:54:34.123456Z",
        ),
        (
            "2026-09-13T11:54:34.1234567Z",
            123_456_000,
            "2026-09-13T11:54:34.123456Z",
        ),
        (
            "2026-09-13T11:54:34.1Z",
            100_000_000,
            "2026-09-13T11:54:34.100000Z",
        ),
        (
            "2026-09-13T11:54:34.12Z",
            120_000_000,
            "2026-09-13T11:54:34.120000Z",
        ),
    ] {
        let parsed = datetime::parse(text).unwrap();
        // 先钉值：亚微秒必须已经被丢掉，否则相等比较在两次读之间永远不成立。
        assert_eq!(
            parsed.nanosecond(),
            expected_nanos,
            "解析 {text} 之后亚微秒没截干净"
        );
        // 再钉渲染。
        assert_eq!(datetime::format(&parsed), expected_text, "解析 {text}");
    }
}

/// 六位小数走一整圈 serde 也不掉精度：真实存档里的时间戳大多长这样。
#[test]
fn rule2_microsecond_timestamps_survive_a_serde_round_trip() {
    let json = r#"{"id":"x","vendor":"codex","label":"l","remainingPct":12.5,"observedAt":"2026-09-19T09:31:20.583134Z","resetAt":"2026-09-19T11:20:00.045940Z"}"#;
    let quota: QuotaWindow = serde_json::from_str(json).unwrap();
    let back = serde_json::to_string(&quota).unwrap();
    assert!(
        back.contains(r#""observedAt":"2026-09-19T09:31:20.583134Z""#),
        "{back}"
    );
    assert!(
        back.contains(r#""resetAt":"2026-09-19T11:20:00.045940Z""#),
        "{back}"
    );
}

// ── 规矩 3：windowDuration 在线上是整数秒 ──────────────────────────────────

#[test]
fn rule3_window_duration_is_integer_seconds_on_the_wire() {
    let quota = QuotaWindow {
        window_duration: Some(TimeDelta::hours(5)),
        ..bare_quota()
    };
    let json = serde_json::to_string(&quota).unwrap();
    assert!(json.contains(r#""windowDurationSeconds":18000"#), "{json}");

    let parsed: QuotaWindow = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.window_duration, Some(TimeDelta::seconds(18000)));
}

// ── 规矩 4：schemaVersion 输出恒为 1，读到什么都不影响解析 ────────────────

#[test]
fn rule4_schema_version_is_always_one_and_ignored_when_reading() {
    assert_eq!(UsageReport::SCHEMA_VERSION, 1);
    assert_eq!(VersionTag::VALUE, 1);

    // 未来版本的报文：schemaVersion 是 99，照样解析，输出又变回 1。
    let future = r#"{"schemaVersion":99,"generatedAt":"2026-09-19T06:00:00.000Z"}"#;
    let report: UsageReport = serde_json::from_str(future).unwrap();
    assert!(
        serde_json::to_string(&report)
            .unwrap()
            .starts_with(r#"{"schemaVersion":1,"#),
        "版本号应恒为 1"
    );

    // 缺键也能解析。
    let legacy = r#"{"generatedAt":"2026-09-19T06:00:00.000Z"}"#;
    let report: UsageReport = serde_json::from_str(legacy).unwrap();
    assert_eq!(report.generated_at, at(2026, 9, 19, 6, 0, 0));
}

// ── 规矩 5：remainingPct 是 f64，42.5 / 100.0 / 0.0 原样 ──────────────────

#[test]
fn rule5_remaining_pct_keeps_its_float_shape() {
    for (value, expected) in [(42.5, "42.5"), (100.0, "100.0"), (0.0, "0.0")] {
        let quota = QuotaWindow {
            remaining_pct: value,
            ..bare_quota()
        };
        let json = serde_json::to_string(&quota).unwrap();
        assert!(
            json.contains(&format!(r#""remainingPct":{expected}"#)),
            "{value} 应写成 {expected}：{json}"
        );
    }
}

#[test]
fn rule5_integer_shaped_percentages_are_read_as_floats() {
    let json = r#"{"id":"x","vendor":"codex","label":"l","remainingPct":100,"observedAt":"2026-09-19T05:53:10.000Z"}"#;
    let quota: QuotaWindow = serde_json::from_str(json).unwrap();
    assert_eq!(quota.remaining_pct, 100.0);
    assert!(
        serde_json::to_string(&quota)
            .unwrap()
            .contains(r#""remainingPct":100.0"#)
    );
}

// ── 规矩 6：token 计数是整数 ───────────────────────────────────────────────

#[test]
fn rule6_token_counts_are_integers_never_floats() {
    let bucket = TokenBucket {
        input: 12345,
        output: 6789,
        cache_read: 2_345_678,
        cache_write: 98765,
        ..TokenBucket::empty(at(2026, 9, 19, 5, 45, 0), "claude", "claude-fable-5-1")
    };
    let json = serde_json::to_string(&bucket).unwrap();
    assert!(
        json.contains(r#""input":12345,"output":6789,"cacheRead":2345678,"cacheWrite":98765"#),
        "{json}"
    );

    // 超过 f64 精确整数范围的计数也不会被四舍五入。
    let huge = TokenBucket {
        input: 9_007_199_254_740_993,
        ..TokenBucket::empty(at(2026, 9, 19, 5, 45, 0), "claude", "m")
    };
    let text = serde_json::to_string(&huge).unwrap();
    assert!(text.contains(r#""input":9007199254740993"#), "{text}");
    let back: TokenBucket = serde_json::from_str(&text).unwrap();
    assert_eq!(back.input, 9_007_199_254_740_993);
}

// ── 规矩 7：非 ASCII 不转义 ───────────────────────────────────────────────

#[test]
fn rule7_non_ascii_is_emitted_as_utf8_not_escaped() {
    let beacon = Beacon::new("7c1e9a4b2d38", "工位 Mac", Protocol::DEFAULT_PORT);
    let text = beacon.encode();
    assert!(text.contains("工位 Mac"), "{text}");
    assert!(!text.contains("\\u"), "不应出现 \\u 转义：{text}");

    let mut notices = BTreeMap::new();
    notices.insert("codex".to_string(), "额度读取失败（未登录）".to_string());
    let report = UsageReport {
        notices,
        ..UsageReport::empty(at(2026, 9, 19, 6, 0, 0))
    };
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains("额度读取失败（未登录）"), "{json}");
    assert!(!json.contains("\\u"), "{json}");
}

// ── 规矩 8：缺键时的回退值 ────────────────────────────────────────────────

/// 新版本加的键，旧解析器要能视而不见：只挑自己认识的键，不因陌生键整份失败。
#[test]
fn rule8_unknown_keys_are_ignored_for_forward_compatibility() {
    let future = r#"{
        "schemaVersion": 2,
        "generatedAt": "2026-09-19T06:00:00.000Z",
        "budgets": [{"id": "x"}],
        "sessions": [{
            "id": "s", "vendor": "codex", "title": "无标题",
            "lastActivityAt": "2026-09-19T03:20:00.000Z", "costUsd": 1.5
        }]
    }"#;
    let report: UsageReport = serde_json::from_str(future).unwrap();
    assert_eq!(report.sessions.len(), 1);
    assert_eq!(report.sessions[0].id, "s");
}

#[test]
fn rule8_missing_lists_notices_flags_and_counts_fall_back_to_empty() {
    // accounts / quotas / sessions / turns / usage 缺键 → 空列表；notices 缺键 → 空表。
    let report: UsageReport =
        serde_json::from_str(r#"{"generatedAt":"2026-09-19T06:00:00.000Z"}"#).unwrap();
    assert!(report.accounts.is_empty());
    assert!(report.quotas.is_empty());
    assert!(report.sessions.is_empty());
    assert!(report.turns.is_empty());
    assert!(report.usage.is_empty());
    assert!(report.notices.is_empty());

    // isLive 缺键 → false。
    let session: Session = serde_json::from_str(
        r#"{"id":"s","vendor":"codex","title":"无标题","lastActivityAt":"2026-09-19T03:20:00.000Z"}"#,
    )
    .unwrap();
    assert!(!session.is_live);
    assert_eq!(session.workspace, None);

    // input / output / cacheRead / cacheWrite 缺键 → 0。
    let bucket: TokenBucket = serde_json::from_str(
        r#"{"start":"2026-09-19T05:45:00.000Z","vendor":"codex","model":"m"}"#,
    )
    .unwrap();
    assert_eq!(
        (
            bucket.input,
            bucket.output,
            bucket.cache_read,
            bucket.cache_write
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(bucket.total(), 0);
}

/// `email` 是 schemaVersion 1 内的追加字段：旧数据缺这个键要能解析成 `None`。
#[test]
fn rule8_account_without_email_key_parses_as_none() {
    let account: AccountInfo = serde_json::from_str(
        r#"{"vendor":"claude","key":"a1","plan":"max_5x","observedAt":"2026-09-19T05:53:10.000Z","isCurrent":true}"#,
    )
    .unwrap();
    assert_eq!(account.email, None);
}

/// 键序由字段声明顺序决定：`email` 紧跟在 `plan` 之后，`None` 写成显式 null。
#[test]
fn account_email_is_an_explicit_null_right_after_plan() {
    let account = AccountInfo {
        vendor: "claude".into(),
        key: "a1".into(),
        plan: None,
        email: None,
        observed_at: at(2026, 9, 19, 5, 53, 10),
        is_current: true,
    };
    assert_eq!(
        serde_json::to_string(&account).unwrap(),
        r#"{"vendor":"claude","key":"a1","plan":null,"email":null,"observedAt":"2026-09-19T05:53:10.000000Z","isCurrent":true}"#
    );
}

#[test]
fn rule8_empty_report_round_trips_to_the_documented_shape() {
    let report = UsageReport::empty(at(2026, 9, 19, 6, 0, 0));
    let json = serde_json::to_string(&report).unwrap();
    assert_eq!(
        json,
        r#"{"schemaVersion":1,"generatedAt":"2026-09-19T06:00:00.000000Z","accounts":[],"quotas":[],"sessions":[],"turns":[],"usage":[],"notices":{}}"#
    );
}

// ── 常量 ──────────────────────────────────────────────────────────────────

#[test]
fn protocol_constants_are_pinned() {
    assert_eq!(Protocol::VERSION, 1);
    assert_eq!(Protocol::DEFAULT_PORT, 47830);
    assert_eq!(Protocol::DISCOVERY_PORT, 47831);
    assert_eq!(Protocol::WEBSOCKET_PATH, "/ws");
    assert_eq!(Protocol::BEACON_TYPE, "quotanest-beacon");
    assert_eq!(TokenBucket::PERIOD, TimeDelta::minutes(15));
}

// ── 派生方法 ──────────────────────────────────────────────────────────────

#[test]
fn turn_is_running_true_only_for_running_state() {
    let base = Turn {
        session_id: "s".into(),
        turn_id: "t".into(),
        vendor: "claude".into(),
        state: TurnState::Running,
        started_at: None,
        observed_at: at(2026, 9, 19, 5, 54, 12),
        message: None,
    };
    for (state, running) in [
        (TurnState::Running, true),
        (TurnState::Completed, false),
        (TurnState::Ended, false),
    ] {
        let turn = Turn {
            state,
            ..base.clone()
        };
        assert_eq!(turn.is_running(), running, "{state:?}");
    }
}

#[test]
fn usage_report_running_turns_filters_open_turns() {
    let turn = |state| Turn {
        session_id: "s".into(),
        turn_id: format!("{state:?}"),
        vendor: "claude".into(),
        state,
        started_at: None,
        observed_at: at(2026, 9, 19, 5, 54, 12),
        message: None,
    };
    let report = UsageReport {
        turns: vec![
            turn(TurnState::Running),
            turn(TurnState::Completed),
            turn(TurnState::Ended),
        ],
        ..UsageReport::empty(at(2026, 9, 19, 5, 54, 34))
    };
    let states: Vec<TurnState> = report.running_turns().map(|t| t.state).collect();
    assert_eq!(states, vec![TurnState::Running]);
}

#[test]
fn token_bucket_total_and_add_are_immutable() {
    let bucket = TokenBucket {
        input: 1,
        output: 2,
        cache_read: 3,
        cache_write: 4,
        ..TokenBucket::empty(at(2026, 9, 19, 5, 45, 0), "claude", "m")
    };
    assert_eq!(bucket.total(), 10);

    let merged = bucket.add(TokenDelta {
        input: 10,
        cache_write: 1,
        ..TokenDelta::default()
    });
    assert_eq!(
        (
            merged.input,
            merged.output,
            merged.cache_read,
            merged.cache_write
        ),
        (11, 2, 3, 5)
    );
    // 原实例不变。
    assert_eq!(bucket.input, 1);
    assert_eq!(bucket.cache_write, 4);
}

#[test]
fn token_bucket_period_start_floors_to_quarter_hours() {
    for (minute, second, expected) in [
        (0, 0, 0),
        (14, 59, 0),
        (15, 1, 15),
        (29, 59, 15),
        (44, 0, 30),
        (59, 59, 45),
    ] {
        let start = TokenBucket::period_start(at(2026, 9, 19, 5, minute, second));
        assert_eq!(start, at(2026, 9, 19, 5, expected, 0), "{minute}:{second}");
    }
    // 亚秒部分也被抹掉。
    let precise = Utc.timestamp_nanos(1_789_300_474_123_456_789);
    assert_eq!(
        TokenBucket::period_start(precise).timestamp_subsec_nanos(),
        0
    );
}

// ── 帧编解码 ──────────────────────────────────────────────────────────────

#[test]
fn message_encode_puts_the_type_tag_first() {
    let message = Message::Auth {
        token: "ab12cd34ef56ab78cd90ef12".into(),
    };
    assert_eq!(
        message.encode(),
        r#"{"type":"auth","token":"ab12cd34ef56ab78cd90ef12"}"#
    );
    assert_eq!(Message::Ping.encode(), r#"{"type":"ping"}"#);
    assert_eq!(Message::Pong.encode(), r#"{"type":"pong"}"#);
}

#[test]
fn message_decode_rejects_unknown_types() {
    assert!(Message::decode(r#"{"type":"nope"}"#).is_err());
    assert!(Message::decode("not json").is_err());
    assert!(
        Message::decode(r#"{"type":"auth"}"#).is_err(),
        "auth 缺 token 应报错"
    );
}

#[test]
fn beacon_decode_returns_none_for_foreign_or_broken_datagrams() {
    let beacon = Beacon::new("7c1e9a4b2d38", "工位 Mac", 47830);
    assert_eq!(Beacon::decode(&beacon.encode()), Some(beacon));
    // 别人家的广播。
    assert_eq!(
        Beacon::decode(r#"{"type":"mdns","serverId":"x","serverName":"y","port":1}"#),
        None
    );
    // 缺 type。
    assert_eq!(
        Beacon::decode(r#"{"serverId":"x","serverName":"y","port":1}"#),
        None
    );
    // 根本不是 JSON。
    assert_eq!(Beacon::decode("\u{1}\u{2}\u{3}"), None);
    // protocolVersion 缺失不影响解析。
    let without_version = r#"{"type":"quotanest-beacon","serverId":"x","serverName":"y","port":1}"#;
    assert_eq!(Beacon::decode(without_version).map(|b| b.port), Some(1));
}

#[test]
fn turn_state_and_event_kind_use_camel_case_variant_names() {
    assert_eq!(
        serde_json::to_string(&TurnState::Running).unwrap(),
        r#""running""#
    );
    assert_eq!(
        serde_json::to_string(&TurnState::Ended).unwrap(),
        r#""ended""#
    );
    assert_eq!(
        serde_json::to_string(&HudEventKind::TurnCompleted).unwrap(),
        r#""turnCompleted""#
    );
    assert_eq!(
        serde_json::to_string(&HudEventKind::QuotaExhausted).unwrap(),
        r#""quotaExhausted""#
    );
}
