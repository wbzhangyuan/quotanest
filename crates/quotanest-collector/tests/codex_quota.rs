//! `CodexQuota` 与 `parse_codex_rate_limits` 的用例。
//!
//! 端到端的用例用 `FakePlatform` + `ScriptedProcess` 回放 0.155.0 的脱敏夹具
//! （`fixtures/codex/`）；只验翻译规则的用例直接调纯函数
//! `parse_codex_rate_limits`，不拉进程。
//!
//! 末尾几条盖的是会咬人的边界：空串 accountId、非数字字段、非对象字段、
//! 超界的 epoch，以及「重置时间一路走到采样 id 与告警键」的接缝。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_collector::agents::codex::quota::{CodexQuota, parse_codex_rate_limits};
use quotanest_core::domain::{QuotaErrorKind, QuotaScope, normalize_quota, quota_announced_key};
use quotanest_core::ports::{Platform, QuotaCapability, RunningProcess};
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use serde_json::{Map, Value, json};

mod common;
use common::{object, written};

const EXECUTABLE: &str = "/opt/homebrew/bin/codex";
const CODEX_HOME: &str = "/home/test/.codex";
const RATE_LIMITS_METHOD: &str = "account/rateLimits/read";
const ACCOUNT_METHOD: &str = "account/read";

fn observed_at() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 8, 0, 0)
}

/// 读一个夹具（整份就是一个 JSON-RPC result 对象）。
fn fixture(name: &str) -> Map<String, Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/codex")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!("读不到夹具 {}：{error}", path.display());
    });
    match serde_json::from_str::<Value>(&text).expect("夹具是合法 JSON") {
        Value::Object(object) => object,
        other => panic!("夹具的根不是对象：{other}"),
    }
}

fn result_line(id: &Value, result: &Map<String, Value>) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": Value::Object(result.clone())}).to_string()
}

fn error_line(id: &Value, message: &str) -> String {
    common::error_line(id, -32603, message)
}

/// 造一个按 method 回话的假 app-server：`reply` 返回空表示这条不答。
fn engine_of<F>(reply: F) -> Arc<ScriptedProcess>
where
    F: Fn(&str, &Value) -> Vec<String> + Send + Sync + 'static,
{
    ScriptedProcess::builder()
        .on_stdin(Arc::new(move |line: &str| {
            let Ok(Value::Object(request)) = serde_json::from_str::<Value>(line) else {
                return Vec::new();
            };
            // 通知不回。
            let Some(id) = request.get("id") else {
                return Vec::new();
            };
            let method = request["method"].as_str().expect("请求都带 method");
            reply(method, id)
        }))
        .build()
}

fn platform_with(engine: Arc<ScriptedProcess>) -> Arc<FakePlatform> {
    common::scripted_platform(EXECUTABLE, engine)
}

fn quota_of(platform: Arc<dyn Platform>) -> CodexQuota {
    CodexQuota::new(
        platform,
        EXECUTABLE,
        CODEX_HOME,
        BTreeMap::from([("PATH".to_string(), "/usr/bin".to_string())]),
        Arc::new(FixedClock::new(observed_at())),
    )
    // 可选调用不答的用例要等完宽限期，缩短它让整包测试不被这一条拖慢。
    .with_optional_grace(Duration::from_millis(200))
}

/// 一个桶。`plan_type` 给 `None` 时写进 `null`——键永远在，值可能是 null。
fn bucket(
    limit_id: Option<&str>,
    primary: Option<Value>,
    secondary: Option<Value>,
    plan_type: Option<&str>,
) -> Value {
    let mut map = Map::new();
    if let Some(limit_id) = limit_id {
        map.insert("limitId".to_string(), json!(limit_id));
    }
    if let Some(primary) = primary {
        map.insert("primary".to_string(), primary);
    }
    if let Some(secondary) = secondary {
        map.insert("secondary".to_string(), secondary);
    }
    map.insert(
        "planType".to_string(),
        plan_type.map_or(Value::Null, |plan| json!(plan)),
    );
    Value::Object(map)
}

fn five_hour() -> Value {
    json!({"usedPercent": 14, "windowDurationMins": 300, "resetsAt": 1_789_800_814_i64})
}

fn seven_day() -> Value {
    json!({"usedPercent": 29, "windowDurationMins": 10080})
}

/// 只给 `account/rateLimits/read` 一个 result。
fn rate_limits_results(result: Value) -> BTreeMap<String, Map<String, Value>> {
    BTreeMap::from([(RATE_LIMITS_METHOD.to_string(), object(result))])
}

fn window_ids(reading: &quotanest_core::domain::QuotaReading) -> Vec<String> {
    reading
        .windows
        .iter()
        .map(|window| window.id.clone())
        .collect()
}

// ============================================================== 夹具回放

#[tokio::test(start_paused = true)]
async fn 夹具回放_握手通知与两个调用_翻出_primary_与_secondary() {
    let rate_limits = fixture("rate_limits_0.155.0.json");
    let account_read = fixture("account_read_0.155.0.json");
    let engine = engine_of(move |method, id| match method {
        "initialize" => vec![result_line(
            id,
            &object(json!({"userAgent": "codex 0.155.0"})),
        )],
        RATE_LIMITS_METHOD => vec![result_line(id, &rate_limits)],
        ACCOUNT_METHOD => vec![result_line(id, &account_read)],
        _ => Vec::new(),
    });
    let platform = platform_with(engine);

    let reading = quota_of(platform).read().await.unwrap();

    assert_eq!(reading.observed_at, observed_at());
    assert_eq!(reading.plan.as_deref(), Some("plus"));
    assert_eq!(
        reading.account_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000000")
    );

    assert_eq!(reading.windows.len(), 2);
    let primary = &reading.windows[0];
    assert_eq!(primary.id, "primary");
    assert_eq!(primary.used_percent, 14.0);
    assert_eq!(primary.window_duration, Some(TimeDelta::hours(5)));
    assert_eq!(
        primary.resets_at,
        DateTime::from_timestamp(1_789_800_814, 0)
    );
    assert_eq!(primary.scope, QuotaScope::all());

    let secondary = &reading.windows[1];
    assert_eq!(secondary.id, "secondary");
    assert_eq!(secondary.used_percent, 29.0);
    assert_eq!(secondary.window_duration, Some(TimeDelta::days(7)));
    assert_eq!(
        secondary.resets_at,
        DateTime::from_timestamp(1_789_904_998, 0)
    );
}

#[tokio::test(start_paused = true)]
async fn 夹具回放_进程参数_工作目录_codex_home_与消息顺序() {
    let rate_limits = fixture("rate_limits_0.155.0.json");
    let account_read = fixture("account_read_0.155.0.json");
    let engine = engine_of(move |method, id| match method {
        "initialize" => vec![result_line(id, &Map::new())],
        RATE_LIMITS_METHOD => vec![result_line(id, &rate_limits)],
        ACCOUNT_METHOD => vec![result_line(id, &account_read)],
        _ => Vec::new(),
    });
    let platform = platform_with(engine.clone());

    quota_of(platform).read().await.unwrap();

    assert_eq!(
        engine.arguments().unwrap(),
        ["app-server", "--listen", "stdio://"]
    );
    assert_eq!(engine.working_directory().as_deref(), Some(CODEX_HOME));
    assert_eq!(
        engine.environment().unwrap(),
        BTreeMap::from([
            ("PATH".to_string(), "/usr/bin".to_string()),
            ("CODEX_HOME".to_string(), CODEX_HOME.to_string()),
        ])
    );

    let written = written(&engine);
    assert_eq!(written.len(), 4);
    assert_eq!(
        Value::Object(written[0].clone()),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {"name": "quotanest", "title": "QuotaNest", "version": "0.1.0"},
            },
        })
    );
    assert!(
        !written[1].contains_key("id"),
        "initialized 是通知，没有 id"
    );
    assert_eq!(written[1]["method"], json!("initialized"));
    assert_eq!(written[2]["id"], json!(2));
    assert_eq!(written[2]["method"], json!(RATE_LIMITS_METHOD));
    assert_eq!(written[3]["id"], json!(3));
    assert_eq!(written[3]["method"], json!(ACCOUNT_METHOD));
}

#[tokio::test(start_paused = true)]
async fn 夹具回放_account_read_缺席_plan_仍来自桶() {
    let rate_limits = fixture("rate_limits_0.155.0.json");
    let engine = engine_of(move |method, id| match method {
        "initialize" => vec![result_line(id, &Map::new())],
        RATE_LIMITS_METHOD => vec![result_line(id, &rate_limits)],
        // account/read 故意不答
        _ => Vec::new(),
    });
    let platform = platform_with(engine);

    let reading = quota_of(platform).read().await.unwrap();

    assert_eq!(window_ids(&reading), ["primary", "secondary"]);
    assert_eq!(reading.plan.as_deref(), Some("plus"));
    assert_eq!(
        reading.account_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000000")
    );
}

#[tokio::test(start_paused = true)]
async fn 必选调用回_error_报_engine_failed_且进程被杀() {
    let engine = engine_of(|method, id| match method {
        "initialize" => vec![result_line(id, &Map::new())],
        RATE_LIMITS_METHOD => vec![error_line(id, "not authenticated")],
        _ => Vec::new(),
    });
    let platform = platform_with(engine.clone());

    let error = quota_of(platform).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("not authenticated"));
    assert_eq!(engine.exit_code().await, -1, "失败路径上进程也要被杀");
}

// ================================================= parse_codex_rate_limits

#[test]
fn 老形状_只有_rate_limits_没有_by_limit_id() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimits": bucket(
                Some("codex"),
                Some(five_hour()),
                Some(seven_day()),
                Some("pro"),
            ),
            "accountId": "acct-1",
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["primary", "secondary"]);
    assert_eq!(reading.windows[0].used_percent, 14.0);
    assert_eq!(
        reading.windows[0].window_duration,
        Some(TimeDelta::hours(5))
    );
    assert_eq!(reading.windows[1].used_percent, 29.0);
    assert_eq!(reading.windows[1].window_duration, Some(TimeDelta::days(7)));
    assert_eq!(reading.plan.as_deref(), Some("pro"));
    assert_eq!(reading.account_id.as_deref(), Some("acct-1"));
}

#[test]
fn 老形状缺_limit_id_字段时按_codex_处理_窗口_id_不加前缀() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimits": bucket(None, Some(five_hour()), Some(seven_day()), None),
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["primary", "secondary"]);
}

#[test]
fn 多_limit_的_map_形状_codex_桶排前_其余按_limit_id_升序() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            // 故意把 codex 放中间、zeta 放最前，验证排序不是插入序。
            "rateLimitsByLimitId": {
                "zeta": bucket(
                    Some("zeta"),
                    Some(json!({"usedPercent": 3})),
                    Some(json!({"usedPercent": 4})),
                    None,
                ),
                "codex": bucket(Some("codex"), Some(five_hour()), Some(seven_day()), None),
                "alpha": bucket(Some("alpha"), Some(json!({"usedPercent": 1})), None, None),
            },
            // 有 rateLimitsByLimitId 时这个单桶要被忽略。
            "rateLimits": bucket(Some("ignored"), Some(json!({"usedPercent": 99})), None, None),
        })),
        observed_at(),
    );

    assert_eq!(
        window_ids(&reading),
        [
            "primary",
            "secondary",
            "alpha:primary",
            "zeta:primary",
            "zeta:secondary",
        ]
    );
    assert_eq!(reading.windows[0].used_percent, 14.0);
}

#[test]
fn rate_limits_by_limit_id_为空对象时退回单桶() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {},
            "rateLimits": bucket(Some("codex"), Some(five_hour()), None, None),
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["primary"]);
}

#[test]
fn 缺_used_percent_的槽跳过() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {
                "codex": bucket(
                    Some("codex"),
                    // primary 只有窗口长度、没有已用百分比：不成窗口。
                    Some(json!({"windowDurationMins": 300})),
                    Some(seven_day()),
                    None,
                ),
            },
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["secondary"]);
    assert_eq!(reading.windows[0].used_percent, 29.0);
}

#[test]
fn 槽缺席时跳过_两个槽都缺时窗口为空() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {"codex": bucket(Some("codex"), None, None, None)},
        })),
        observed_at(),
    );

    assert!(reading.windows.is_empty());
}

#[test]
fn 顶层_account_id_缺失时退_account_email_小写() {
    let results = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "rateLimits": bucket(Some("codex"), Some(five_hour()), None, Some("plus")),
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({
                "account": {"type": "chatgpt", "email": "User@Example.COM", "planType": "team"},
            })),
        ),
    ]);

    let reading = parse_codex_rate_limits(&results, observed_at());

    assert_eq!(reading.account_id.as_deref(), Some("user@example.com"));
    assert_eq!(
        reading.account_email.as_deref(),
        Some("User@Example.COM"),
        "邮箱原样，大小写保留"
    );
    assert_eq!(
        reading.plan.as_deref(),
        Some("plus"),
        "桶里的 planType 优先"
    );
}

/// 顶层 accountId 在场时账号标识不受邮箱影响，邮箱仍然原样出口。
#[test]
fn account_email_原样出口_不受顶层_account_id_影响() {
    let results = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "accountId": "acct-1",
                "rateLimits": bucket(Some("codex"), Some(five_hour()), None, Some("plus")),
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({"account": {"email": "User@Example.COM"}})),
        ),
    ]);

    let reading = parse_codex_rate_limits(&results, observed_at());

    assert_eq!(reading.account_id.as_deref(), Some("acct-1"));
    assert_eq!(
        reading.account_email.as_deref(),
        Some("User@Example.COM"),
        "邮箱不转小写"
    );
}

/// `account/read` 缺席或邮箱为空串时没有邮箱。
#[test]
fn account_email_缺席或空串为_none() {
    let only_rate_limits = BTreeMap::from([(
        RATE_LIMITS_METHOD.to_string(),
        object(json!({
            "accountId": "acct-1",
            "rateLimits": bucket(Some("codex"), Some(five_hour()), None, None),
        })),
    )]);
    assert_eq!(
        parse_codex_rate_limits(&only_rate_limits, observed_at()).account_email,
        None
    );

    let empty_email = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "accountId": "acct-1",
                "rateLimits": bucket(Some("codex"), Some(five_hour()), None, None),
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({"account": {"email": ""}})),
        ),
    ]);
    assert_eq!(
        parse_codex_rate_limits(&empty_email, observed_at()).account_email,
        None
    );
}

#[test]
fn 桶_plan_type_全空时退_account_plan_type() {
    let results = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "rateLimitsByLimitId": {
                    // planType 为 null
                    "codex": bucket(Some("codex"), Some(five_hour()), None, None),
                    // 空串不算
                    "alpha": bucket(
                        Some("alpha"),
                        Some(json!({"usedPercent": 1})),
                        None,
                        Some(""),
                    ),
                },
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({"account": {"planType": "business"}})),
        ),
    ]);

    let reading = parse_codex_rate_limits(&results, observed_at());

    assert_eq!(reading.plan.as_deref(), Some("business"));
    assert_eq!(reading.account_id, None, "两处都没有账号标识");
}

#[test]
fn 桶_plan_type_按窗口顺序取第一个非空_codex_桶优先() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {
                "alpha": bucket(
                    Some("alpha"),
                    Some(json!({"usedPercent": 1})),
                    None,
                    Some("alpha-plan"),
                ),
                "codex": bucket(Some("codex"), Some(five_hour()), None, Some("codex-plan")),
            },
        })),
        observed_at(),
    );

    assert_eq!(reading.plan.as_deref(), Some("codex-plan"));
}

#[test]
fn 字段不是对象时按空对象处理_不让整次取数报废() {
    // 非对象（含标量、数组、null）当空对象——这几种形状都要喂一遍。
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            // 桶的值不是对象：当空桶，没有槽。
            "rateLimitsByLimitId": {"codex": "not-an-object", "alpha": []},
        })),
        observed_at(),
    );
    assert!(reading.windows.is_empty());
    assert_eq!(reading.plan, None);

    // rateLimitsByLimitId 整个不是对象时，退回单桶那一支。
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": 7,
            "rateLimits": bucket(Some("codex"), Some(five_hour()), None, Some("plus")),
        })),
        observed_at(),
    );
    assert_eq!(window_ids(&reading), ["primary"]);
    assert_eq!(reading.plan.as_deref(), Some("plus"));
}

#[test]
fn 必选结果整个缺席时给空读数而不是失败() {
    let reading = parse_codex_rate_limits(&BTreeMap::new(), observed_at());

    assert_eq!(reading.observed_at, observed_at());
    assert!(reading.windows.is_empty());
    assert_eq!(reading.plan, None);
    assert_eq!(reading.account_id, None);
}

// ===================================================== 三条会咬人的规则

#[test]
fn 空串_account_id_当作没有账号_退_email_两处都空则为_none() {
    // 顶层 accountId 是空串：不能当成「有账号」，否则采样 id 会多一个 `@`，
    // 告警键跟着变，迁移后认不出旧键、已发过的告警重发一遍。
    let with_email = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "rateLimits": bucket(Some("codex"), Some(five_hour()), None, None),
                "accountId": "",
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({"account": {"email": "A@B.COM"}})),
        ),
    ]);
    assert_eq!(
        parse_codex_rate_limits(&with_email, observed_at())
            .account_id
            .as_deref(),
        Some("a@b.com"),
    );

    // 两处都是空串：没有账号。
    let both_empty = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            object(json!({
                "rateLimits": bucket(Some("codex"), Some(five_hour()), None, None),
                "accountId": "",
            })),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            object(json!({"account": {"email": ""}})),
        ),
    ]);
    assert_eq!(
        parse_codex_rate_limits(&both_empty, observed_at()).account_id,
        None,
    );
}

#[test]
fn 字段不是数字时按缺失处理_一个脏槽只丢它自己() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {
                "codex": bucket(
                    Some("codex"),
                    // usedPercent 不是数字：整个槽丢掉。
                    Some(json!({"usedPercent": "14", "windowDurationMins": 300})),
                    // 只有 usedPercent 是数字：窗口成立，另两项按缺失。
                    Some(json!({
                        "usedPercent": 29.5,
                        "windowDurationMins": true,
                        "resetsAt": "1789800814",
                    })),
                    None,
                ),
            },
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["secondary"]);
    assert_eq!(reading.windows[0].used_percent, 29.5);
    assert_eq!(reading.windows[0].window_duration, None);
    assert_eq!(reading.windows[0].resets_at, None);
}

#[test]
fn 非整数与超界的_epoch_不让整次取数报废() {
    let reading = parse_codex_rate_limits(
        &rate_limits_results(json!({
            "rateLimitsByLimitId": {
                "codex": bucket(
                    Some("codex"),
                    // 小数向零截断，不四舍五入。
                    Some(json!({"usedPercent": 1, "windowDurationMins": 300.9, "resetsAt": 1.9})),
                    // 超出 chrono 能表示的范围：当作读不到重置时间，窗口本身还在——
                    // 一个坏掉的 epoch 不该让整次取数报废。
                    Some(json!({"usedPercent": 2, "resetsAt": 1_000_000_000_000_000_i64})),
                    None,
                ),
            },
        })),
        observed_at(),
    );

    assert_eq!(window_ids(&reading), ["primary", "secondary"]);
    assert_eq!(
        reading.windows[0].window_duration,
        Some(TimeDelta::minutes(300))
    );
    assert_eq!(reading.windows[0].resets_at, DateTime::from_timestamp(1, 0));
    assert_eq!(reading.windows[1].resets_at, None);
}

// =============================== 接缝：重置时间一路走到采样 id 与告警键

/// 夹具的 `resetsAt` 走完 `parse → normalize_quota → quota_announced_key` 这条链，
/// 键里必须是微秒 epoch 整数。
///
/// **Codex 这条线上根本没有时间戳字符串**：`resetsAt` 是秒级整数 epoch
/// （夹具里是 `1789800814`），从来不经过字符串。键也改成整数之后，这条链
/// 从头到尾没有任何「时间怎么打印」的决定参与——秒级 epoch 进来，微秒 epoch 出去。
#[test]
fn 夹具的重置时间进告警键时是微秒_epoch() {
    let results = BTreeMap::from([
        (
            RATE_LIMITS_METHOD.to_string(),
            fixture("rate_limits_0.155.0.json"),
        ),
        (
            ACCOUNT_METHOD.to_string(),
            fixture("account_read_0.155.0.json"),
        ),
    ]);
    let reading = parse_codex_rate_limits(&results, observed_at());
    let normalized = normalize_quota("codex", &reading, "probe");

    // 1789800814 秒 = 2026-09-19T06:53:34Z，换成微秒就是 ×10^6。
    let key = quota_announced_key(&normalized.windows[0], 20.0);
    assert!(
        key.ends_with(":1789800814000000"),
        "告警键的重置时间段写法不对：{key}"
    );
    // 整数里装不下任何一种时间写法，这两条因此是结构性的而不是巧合。
    assert!(!key.contains("+00:00"), "键里不许出现偏移量写法：{key}");
    assert!(
        !key.contains('T') && !key.contains('Z'),
        "键里混进了 ISO 串：{key}"
    );

    // 有账号时采样 id 是 `codex:primary@<hmac>`，`@` 只此一个。
    assert!(
        key.starts_with("quota:codex:primary@"),
        "采样 id 的形状不对：{key}"
    );
    assert_eq!(key.matches('@').count(), 1, "多一个 @ 就认不出旧键：{key}");
    // 告警键里的采样口径与落库采样的 windowId 必须是同一个。
    assert!(
        key.starts_with(&format!("quota:{}:", normalized.samples[0].window_id)),
        "键里的采样 id 与落库采样对不上：{key}"
    );

    // 没有账号（含空串）时不许多出一个 `@`。
    let mut anonymous = reading.clone();
    anonymous.account_id = Some(String::new());
    let anonymous = normalize_quota("codex", &anonymous, "probe");
    let key = quota_announced_key(&anonymous.windows[0], 20.0);
    assert_eq!(key.matches('@').count(), 0, "空串账号不该拼出 @：{key}");
    assert!(key.starts_with("quota:codex:primary:"), "{key}");
    assert!(key.ends_with(":1789800814000000"), "{key}");
}
