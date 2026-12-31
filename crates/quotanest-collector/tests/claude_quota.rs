//! `ClaudeQuota` 与它那几个纯函数的用例。
//!
//! 引擎输出用 `FakePlatform` + `ScriptedProcess` 回放，成功那一条用本机探针脱敏出来的
//! 夹具 `fixtures/claude/get_usage_2.1.278.jsonl`。
//!
//! 「auth 拉不起来」这条用本文件末尾的 [`AuthUnavailable`] 包一层平台，
//! 在 `ProcessRunner::start` 上把 `auth …` 那次调用挡成 `Err`——
//! `ScriptFactory` 本身不能失败。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use quotanest_collector::agents::claude::quota::{
    CLAUDE_AUTH_STATUS_ARGUMENTS, CLAUDE_USAGE_ARGUMENTS, CLAUDE_USAGE_REQUEST_ID,
    CLAUDE_USAGE_REQUEST_LINE, ClaudeQuota, claude_account_email, claude_account_id,
    claude_auth_status_arguments, claude_engine_environment, claude_plan, claude_usage_arguments,
    parse_claude_auth_status, parse_claude_usage_line,
};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope};
use quotanest_core::ports::{
    Platform, PlatformFileSystem, PlatformPaths, PortError, PortResult, ProcessRunner,
    QuotaCapability, RunningProcess,
};
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use quotanest_protocol::datetime;
use serde_json::{Value, json};

mod common;
use common::object;

const EXECUTABLE: &str = "/home/test/.local/bin/claude";
const CONFIG_DIRECTORY: &str = "/home/test/.claude";
const PROFILE_PATH: &str = "/home/test/.claude.json";

/// 固定的观测时刻。
fn observed_at() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 5, 54, 34)
}

/// 夹具里那一行成功响应，真机脱敏后一个字节都没改。
fn fixture_line() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/claude/get_usage_2.1.278.jsonl");
    let text = std::fs::read_to_string(&path).expect("读得到额度夹具");
    text.lines()
        .find(|line| !line.trim().is_empty())
        .expect("夹具至少有一行")
        .to_string()
}

/// 把一个 `response.response` 负载包成引擎会吐的那一行。
fn success_line(payload: Value) -> String {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": CLAUDE_USAGE_REQUEST_ID,
            "response": payload,
        },
    })
    .to_string()
}

/// 没有套餐额度的那一行。
fn no_plan_line() -> String {
    success_line(json!({"subscription_type": "pro", "rate_limits_available": false}))
}

/// 一个按参数分流的假 `claude`：`auth …` 走 `auth`，其余是额度引擎。
///
/// `auth` 为 `None` 时 `auth …` 那一支会 panic：本用例不该拉 auth status。
fn platform_with(
    engine_stdout: Vec<String>,
    auth: Option<Arc<dyn Fn() -> Arc<ScriptedProcess> + Send + Sync>>,
    files: Vec<(&str, String)>,
) -> Arc<FakePlatform> {
    let mut builder = FakePlatform::builder();
    for (path, contents) in files {
        builder = builder.file(path, contents);
    }
    Arc::new(
        builder
            .script(
                EXECUTABLE,
                Arc::new(move |arguments: &[String]| {
                    if arguments.first().map(String::as_str) == Some("auth") {
                        let auth = auth.as_ref().expect("本用例不该拉 auth status");
                        return auth();
                    }
                    ScriptedProcess::builder()
                        .stdout_lines(engine_stdout.clone())
                        .build()
                }),
            )
            .build(),
    )
}

/// 短超时，让虚拟时间走得完。
fn quota_of(platform: Arc<dyn Platform>, profile: Option<&str>) -> ClaudeQuota {
    let mut quota = ClaudeQuota::new(
        platform,
        EXECUTABLE,
        Arc::new(FixedClock::new(observed_at())),
    )
    .with_working_directory(CONFIG_DIRECTORY)
    .with_timeout(Duration::from_secs(2))
    .with_auth_timeout(Duration::from_millis(100))
    .with_exit_drain(Duration::from_millis(50));
    if let Some(profile) = profile {
        quota = quota.with_profile_path(profile);
    }
    quota
}

/// 默认带档案路径的那一份。
fn quota_with_profile(platform: Arc<dyn Platform>) -> ClaudeQuota {
    quota_of(platform, Some(PROFILE_PATH))
}

fn window_ids(reading: &QuotaReading) -> Vec<&str> {
    reading.windows.iter().map(|w| w.id.as_str()).collect()
}

// ================================================= parse_claude_usage_line

#[tokio::test]
async fn 夹具那一行_三个窗口_顺序固定_resets_at_是_utc() {
    let reading = parse_claude_usage_line(&fixture_line(), observed_at())
        .expect("夹具那一行不是失败")
        .expect("夹具那一行就是答案");

    assert_eq!(reading.observed_at, observed_at());
    assert_eq!(
        reading.plan.as_deref(),
        Some("max"),
        "plan 的基础值是响应里的 subscription_type"
    );
    assert_eq!(
        window_ids(&reading),
        ["five_hour", "seven_day", "seven_day_fable"]
    );

    let session = &reading.windows[0];
    assert_eq!(session.used_percent, 32.0);
    assert_eq!(session.window_duration, Some(TimeDelta::hours(5)));
    assert_eq!(session.scope, QuotaScope::all());
    assert_eq!(
        session.resets_at,
        Some(
            Utc.with_ymd_and_hms(2026, 9, 19, 6, 20, 0)
                .single()
                .unwrap()
                + TimeDelta::microseconds(284_217)
        )
    );

    let weekly = &reading.windows[1];
    assert_eq!(weekly.used_percent, 70.0);
    assert_eq!(weekly.window_duration, Some(TimeDelta::days(7)));
    assert_eq!(weekly.scope, QuotaScope::all());
    assert_eq!(
        weekly.resets_at,
        Some(
            Utc.with_ymd_and_hms(2026, 9, 20, 19, 0, 0)
                .single()
                .unwrap()
                + TimeDelta::microseconds(284_245)
        )
    );

    let scoped = &reading.windows[2];
    assert_eq!(
        scoped.used_percent, 89.0,
        "weekly_scoped 的百分比取 percent"
    );
    assert_eq!(scoped.window_duration, Some(TimeDelta::days(7)));
    assert_eq!(
        scoped.scope,
        QuotaScope::model("fable", Some("Fable".to_string()))
    );
    assert_eq!(
        scoped.resets_at,
        Some(
            Utc.with_ymd_and_hms(2026, 9, 20, 19, 0, 0)
                .single()
                .unwrap()
                + TimeDelta::microseconds(284_485)
        )
    );
}

#[tokio::test]
async fn 夹具的_resets_at_是偏移量写法_格式化回去必须是_z() {
    // 夹具里这三个 resets_at 写的都是 `+00:00`，不是 `Z`——偏移量写法在 Claude
    // 这条线上真实存在，不是只有 Codex 才有。而 resets_at 会被领域层格式化进
    // **要持久化的**已宣布键（`announced_key`），而那里的时间永远写 `Z`。
    // 省掉 parse、把原始串直接拼进键，存档里的旧键就再也对不上，
    // 已发过的告警会重发一遍。这条把 parse → format 这一整条链钉死。
    let raw = fixture_line();
    assert!(
        raw.contains("+00:00") && !raw.contains("284217Z"),
        "夹具里的 resets_at 应当是偏移量写法，夹具变了就要重新想这条规则"
    );

    let reading = parse_claude_usage_line(&raw, observed_at())
        .unwrap()
        .unwrap();

    let formatted: Vec<String> = reading
        .windows
        .iter()
        .map(|window| datetime::format(&window.resets_at.expect("三个窗口都有重置时间")))
        .collect();
    assert_eq!(
        formatted,
        [
            "2026-09-19T06:20:00.284217Z",
            "2026-09-20T19:00:00.284245Z",
            "2026-09-20T19:00:00.284485Z",
        ]
    );
    assert!(
        formatted.iter().all(|text| !text.contains("+00:00")),
        "原始串漏进了格式化结果：{formatted:?}"
    );
}

#[tokio::test]
async fn 噪音行_非_json_非匹配_request_id_都返回_none() {
    assert_eq!(
        parse_claude_usage_line(r#"{"type":"assistant"}"#, observed_at()),
        Ok(None)
    );
    assert_eq!(
        parse_claude_usage_line("not json at all", observed_at()),
        Ok(None)
    );
    assert_eq!(parse_claude_usage_line("[1,2,3]", observed_at()), Ok(None));

    let other = json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": "someone-else", "response": {}},
    })
    .to_string();
    assert_eq!(
        parse_claude_usage_line(&other, observed_at()),
        Ok(None),
        "别人的响应不是我们的答案"
    );
}

#[tokio::test]
async fn subtype_error_报_engine_failed_detail_取_response_error() {
    let line = json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": CLAUDE_USAGE_REQUEST_ID, "error": "usage unavailable"},
    })
    .to_string();

    assert_eq!(
        parse_claude_usage_line(&line, observed_at()),
        Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "usage unavailable"
        ))
    );
}

#[tokio::test]
async fn subtype_error_没有_error_键时_detail_为空() {
    let line = json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": CLAUDE_USAGE_REQUEST_ID},
    })
    .to_string();

    assert_eq!(
        parse_claude_usage_line(&line, observed_at()),
        Err(QuotaError::new(QuotaErrorKind::EngineFailed))
    );
}

#[tokio::test]
async fn 没有_response_负载时报_engine_failed() {
    let line = json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": CLAUDE_USAGE_REQUEST_ID},
    })
    .to_string();

    assert_eq!(
        parse_claude_usage_line(&line, observed_at()),
        Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "control_response 没有 response 负载"
        ))
    );
}

#[tokio::test]
async fn rate_limits_available_不是_true_报_no_plan_quota() {
    assert_eq!(
        parse_claude_usage_line(&no_plan_line(), observed_at()),
        Err(QuotaError::new(QuotaErrorKind::NoPlanQuota))
    );
}

#[tokio::test]
async fn limits_缺席时老键_seven_day_opus_兜底() {
    let line = success_line(json!({
        "subscription_type": "max",
        "rate_limits_available": true,
        "rate_limits": {
            "five_hour": {"utilization": 10, "resets_at": null},
            "seven_day_opus": {"utilization": 55, "resets_at": "2026-09-20T19:00:00Z"},
            "seven_day_sonnet": null,
        },
    }));

    let reading = parse_claude_usage_line(&line, observed_at())
        .unwrap()
        .unwrap();

    assert_eq!(window_ids(&reading), ["five_hour", "seven_day_opus"]);
    let opus = &reading.windows[1];
    assert_eq!(opus.used_percent, 55.0);
    assert_eq!(opus.window_duration, Some(TimeDelta::days(7)));
    assert_eq!(opus.scope, QuotaScope::model("opus", None));
    assert_eq!(
        opus.resets_at,
        Some(
            Utc.with_ymd_and_hms(2026, 9, 20, 19, 0, 0)
                .single()
                .unwrap()
        )
    );
}

#[tokio::test]
async fn limits_给了同_family_时老键不再出一条_且模型窗口按_family_升序() {
    let line = success_line(json!({
        "subscription_type": "max",
        "rate_limits_available": true,
        "rate_limits": {
            "seven_day_opus": {"utilization": 11, "resets_at": null},
            "limits": [
                {"kind": "session", "percent": 1, "scope": null},
                {"kind": "weekly_all", "percent": 2, "scope": null},
                {
                    "kind": "weekly_scoped",
                    "percent": 89,
                    "resets_at": "2026-09-20T19:00:00Z",
                    "scope": {"model": {"id": null, "display_name": "Fable"}},
                },
                {
                    "kind": "weekly_scoped",
                    "percent": 42,
                    "resets_at": null,
                    "scope": {"model": {"id": "claude-opus-5", "display_name": "Opus"}},
                },
            ],
        },
    }));

    let reading = parse_claude_usage_line(&line, observed_at())
        .unwrap()
        .unwrap();

    assert_eq!(
        window_ids(&reading),
        ["seven_day_fable", "seven_day_opus"],
        "family 升序"
    );
    assert_eq!(
        reading.windows[1].used_percent, 42.0,
        "limits[] 胜出，老键 11 被丢掉"
    );
    assert_eq!(
        reading.windows[1].scope,
        QuotaScope::model("opus", Some("Opus".to_string()))
    );
    assert_eq!(
        window_ids(&reading)
            .iter()
            .filter(|id| **id == "seven_day_opus")
            .count(),
        1
    );
}

#[tokio::test]
async fn 请求行里的_request_id_与常量一致() {
    // 常量拼不进 `const`，这条守住两者不走样：id 换了而请求行没换，
    // 解析函数就再也认不出自己的响应。
    assert!(
        CLAUDE_USAGE_REQUEST_LINE.contains(&format!(r#""request_id":"{CLAUDE_USAGE_REQUEST_ID}""#))
    );
    assert_eq!(claude_usage_arguments(), CLAUDE_USAGE_ARGUMENTS.to_vec());
    assert_eq!(
        claude_auth_status_arguments(),
        CLAUDE_AUTH_STATUS_ARGUMENTS.to_vec()
    );
}

// ============================================ claude_plan / claude_account_id

#[tokio::test]
async fn claude_max_加_user_rate_limit_tier_细分到_max_5x() {
    let profile = object(json!({
        "oauthAccount": {
            "organizationType": "claude_max",
            "userRateLimitTier": "default_claude_max_5x",
            "organizationRateLimitTier": "default_claude_max_20x",
        },
    }));

    assert_eq!(
        claude_plan(Some("max"), Some(&profile)).as_deref(),
        Some("max_5x"),
        "userRateLimitTier 优先"
    );
}

#[tokio::test]
async fn user_rate_limit_tier_缺失时退到_organization_rate_limit_tier() {
    let profile = object(json!({
        "oauthAccount": {
            "organizationType": "claude_max",
            "organizationRateLimitTier": "default_claude_max_20x",
        },
    }));

    assert_eq!(
        claude_plan(Some("max"), Some(&profile)).as_deref(),
        Some("max_20x")
    );
}

#[tokio::test]
async fn 不是_max_不是_claude_max_档次未知_档案缺失都保持_subscription_type() {
    let not_max = object(json!({
        "oauthAccount": {"organizationType": "claude_max", "userRateLimitTier": "default_claude_max_5x"},
    }));
    assert_eq!(
        claude_plan(Some("pro"), Some(&not_max)).as_deref(),
        Some("pro")
    );

    let team = object(json!({
        "oauthAccount": {"organizationType": "claude_team", "userRateLimitTier": "default_claude_max_5x"},
    }));
    assert_eq!(
        claude_plan(Some("max"), Some(&team)).as_deref(),
        Some("max")
    );

    let unknown_tier = object(json!({
        "oauthAccount": {"organizationType": "claude_max", "userRateLimitTier": "default_claude_max_99x"},
    }));
    assert_eq!(
        claude_plan(Some("max"), Some(&unknown_tier)).as_deref(),
        Some("max")
    );

    assert_eq!(claude_plan(Some("max"), None).as_deref(), Some("max"));
    assert_eq!(claude_plan(None, None), None);
}

#[tokio::test]
async fn account_id_取_account_uuid_缺失退_organization_uuid() {
    let both =
        object(json!({"oauthAccount": {"accountUuid": "acct-1", "organizationUuid": "org-1"}}));
    assert_eq!(claude_account_id(Some(&both)).as_deref(), Some("acct-1"));

    let org_only = object(json!({"oauthAccount": {"organizationUuid": "org-1"}}));
    assert_eq!(claude_account_id(Some(&org_only)).as_deref(), Some("org-1"));

    let empty_account = object(json!({"oauthAccount": {}}));
    assert_eq!(claude_account_id(Some(&empty_account)), None);
    assert_eq!(claude_account_id(None), None);

    let nonsense = object(json!({"oauthAccount": "nonsense"}));
    assert_eq!(claude_account_id(Some(&nonsense)), None);
}

#[tokio::test]
async fn 空串的账号_id_与档次当作没有() {
    // 漏掉这一支的表现是采样 id 多一个 `@`、告警键跟着变，迁移后认不出旧键、
    // 已发过的告警重发一遍。
    let empty_uuid =
        object(json!({"oauthAccount": {"accountUuid": "", "organizationUuid": "org-2"}}));
    assert_eq!(
        claude_account_id(Some(&empty_uuid)).as_deref(),
        Some("org-2")
    );

    let both_empty = object(json!({"oauthAccount": {"accountUuid": "", "organizationUuid": ""}}));
    assert_eq!(claude_account_id(Some(&both_empty)), None);

    let empty_tier = object(json!({
        "oauthAccount": {
            "organizationType": "claude_max",
            "userRateLimitTier": "",
            "organizationRateLimitTier": "default_claude_max_20x",
        },
    }));
    assert_eq!(
        claude_plan(Some("max"), Some(&empty_tier)).as_deref(),
        Some("max_20x"),
        "空串档次不算数，退到 organizationRateLimitTier"
    );

    // subscription_type 是空串时 plan 为 None，不是空串。
    let line = success_line(json!({"subscription_type": "", "rate_limits_available": true}));
    let reading = parse_claude_usage_line(&line, observed_at())
        .unwrap()
        .unwrap();
    assert_eq!(reading.plan, None);
}

#[tokio::test]
async fn account_email_取_email_address_缺键或空串为_none() {
    let full = object(json!({
        "oauthAccount": {"accountUuid": "acct-1", "emailAddress": "Alice@Example.COM"},
    }));
    assert_eq!(
        claude_account_email(Some(&full)).as_deref(),
        Some("Alice@Example.COM"),
        "原样出口，不改大小写"
    );

    let no_key = object(json!({"oauthAccount": {"accountUuid": "acct-1"}}));
    assert_eq!(claude_account_email(Some(&no_key)), None);

    let empty = object(json!({"oauthAccount": {"emailAddress": ""}}));
    assert_eq!(claude_account_email(Some(&empty)), None);

    let nonsense = object(json!({"oauthAccount": "nonsense"}));
    assert_eq!(claude_account_email(Some(&nonsense)), None);
    assert_eq!(claude_account_email(None), None);
}

#[tokio::test]
async fn parse_claude_auth_status_只认_logged_in_一个键() {
    assert_eq!(
        parse_claude_auth_status(r#"{"loggedIn": false, "email": "a@b.c"}"#),
        Some(false)
    );
    assert_eq!(
        parse_claude_auth_status("  {\"loggedIn\": true}  "),
        Some(true)
    );
    assert_eq!(parse_claude_auth_status(r#"{"loggedIn": "yes"}"#), None);
    assert_eq!(parse_claude_auth_status("Logged in as someone"), None);
    assert_eq!(parse_claude_auth_status("[]"), None);
}

// ================================================================ read()

#[tokio::test(start_paused = true)]
async fn 夹具回放_拿到三个窗口与_plan_max_参数_请求行_环境_工作目录都对() {
    let platform = platform_with(
        vec![r#"{"type":"system"}"#.to_string(), fixture_line()],
        None,
        vec![],
    );

    let reading = quota_with_profile(platform.clone()).read().await.unwrap();

    assert_eq!(reading.observed_at, observed_at());
    assert_eq!(reading.plan.as_deref(), Some("max"));
    assert_eq!(reading.account_id, None, "档案文件不存在，不算错");
    assert_eq!(
        window_ids(&reading),
        ["five_hour", "seven_day", "seven_day_fable"]
    );
    assert_eq!(
        reading
            .windows
            .iter()
            .map(|w| w.used_percent)
            .collect::<Vec<_>>(),
        [32.0, 70.0, 89.0]
    );

    let started = platform.started();
    assert_eq!(started.len(), 1, "只有引擎那一个进程");
    let engine = &started[0];
    assert_eq!(engine.arguments(), Some(claude_usage_arguments()));
    assert_eq!(
        engine.working_directory().as_deref(),
        Some(CONFIG_DIRECTORY)
    );
    assert_eq!(engine.environment(), Some(claude_engine_environment()));
    assert_eq!(engine.stdin_lines(), [CLAUDE_USAGE_REQUEST_LINE]);
    assert_eq!(engine.exit_code().await, -1, "拿到答案后无条件杀进程");
}

#[tokio::test(start_paused = true)]
async fn 档案在场时补上细分档位与账号标识_且每次_read_都重读() {
    let profile = json!({
        "oauthAccount": {
            "organizationType": "claude_max",
            "userRateLimitTier": "default_claude_max_5x",
            "accountUuid": "acct-1",
        },
    })
    .to_string();
    let platform = platform_with(vec![fixture_line()], None, vec![(PROFILE_PATH, profile)]);

    let first = quota_with_profile(platform.clone()).read().await.unwrap();
    assert_eq!(first.plan.as_deref(), Some("max_5x"));
    assert_eq!(first.account_id.as_deref(), Some("acct-1"));

    // 换号：下一次 read 必须看到新档案。
    platform
        .fs()
        .write_as_string(
            PROFILE_PATH,
            &json!({"oauthAccount": {"organizationType": "claude_max", "organizationUuid": "org-2"}})
                .to_string(),
        )
        .await
        .unwrap();
    let second = quota_with_profile(platform.clone()).read().await.unwrap();
    assert_eq!(second.plan.as_deref(), Some("max"), "新档案没有档次字段");
    assert_eq!(second.account_id.as_deref(), Some("org-2"));
}

#[tokio::test(start_paused = true)]
async fn 档案不是_json_不算错_plan_退回_subscription_type_account_id_为空() {
    let platform = platform_with(
        vec![fixture_line()],
        None,
        vec![(PROFILE_PATH, "not json".to_string())],
    );

    let reading = quota_with_profile(platform).read().await.unwrap();

    assert_eq!(reading.plan.as_deref(), Some("max"));
    assert_eq!(reading.account_id, None);
}

#[tokio::test(start_paused = true)]
async fn 没有档案路径时不读文件系统() {
    let platform = platform_with(vec![fixture_line()], None, vec![]);

    let reading = quota_of(platform, None).read().await.unwrap();

    assert_eq!(reading.plan.as_deref(), Some("max"));
    assert_eq!(reading.account_id, None);
}

#[tokio::test(start_paused = true)]
async fn 没有套餐额度加_auth_status_说没登录_判成_not_logged_in() {
    let platform = platform_with(
        vec![no_plan_line()],
        Some(Arc::new(|| {
            // 关掉 stdout 的发送端：stdout 到末尾了，而进程本身没有退出，
            // 退出码仍留给 kill() 写。
            let process = ScriptedProcess::builder()
                .stdout_lines([r#"{"loggedIn": false}"#])
                .build();
            process.close_stdout();
            process
        })),
        vec![],
    );

    let error = quota_with_profile(platform.clone())
        .read()
        .await
        .unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NotLoggedIn));
    let started = platform.started();
    let auth = started.last().unwrap();
    assert_eq!(auth.arguments(), Some(claude_auth_status_arguments()));
    assert_eq!(auth.working_directory().as_deref(), Some(CONFIG_DIRECTORY));
    assert_eq!(auth.environment(), Some(claude_engine_environment()));
    assert_eq!(auth.exit_code().await, -1, "收完即杀");
}

#[tokio::test(start_paused = true)]
async fn auth_status_说已登录_维持_no_plan_quota_按量计费() {
    let platform = platform_with(
        vec![no_plan_line()],
        Some(Arc::new(|| {
            // 关掉 stdout 的发送端：stdout 到末尾了，而进程本身没有退出，
            // 退出码仍留给 kill() 写。
            let process = ScriptedProcess::builder()
                .stdout_lines([r#"{"loggedIn": true, "account": "x"}"#])
                .build();
            process.close_stdout();
            process
        })),
        vec![],
    );

    let error = quota_with_profile(platform).read().await.unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NoPlanQuota));
}

#[tokio::test(start_paused = true)]
async fn auth_status_拉不起来_维持_no_plan_quota() {
    let inner = platform_with(vec![no_plan_line()], None, vec![]);
    let platform: Arc<dyn Platform> = Arc::new(AuthUnavailable { inner });

    let error = quota_with_profile(platform).read().await.unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NoPlanQuota));
}

#[tokio::test(start_paused = true)]
async fn auth_status_超时_维持_no_plan_quota_进程仍被杀() {
    let platform = platform_with(
        vec![no_plan_line()],
        // 永不结束的 stdout、永不退出的进程：只能靠 authTimeout 收场。
        Some(Arc::new(ScriptedProcess::new)),
        vec![],
    );

    let error = quota_with_profile(platform.clone())
        .read()
        .await
        .unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NoPlanQuota));
    assert_eq!(platform.started().last().unwrap().exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn auth_status_输出不是_json_维持_no_plan_quota() {
    let platform = platform_with(
        vec![no_plan_line()],
        Some(Arc::new(|| {
            // 关掉 stdout 的发送端：stdout 到末尾了，而进程本身没有退出，
            // 退出码仍留给 kill() 写。
            let process = ScriptedProcess::builder()
                .stdout_lines(["Logged in as someone"])
                .build();
            process.close_stdout();
            process
        })),
        vec![],
    );

    let error = quota_with_profile(platform).read().await.unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NoPlanQuota));
}

#[tokio::test(start_paused = true)]
async fn 引擎报错_engine_failed_原样上抛_不去问登录状态() {
    let error_line = json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": CLAUDE_USAGE_REQUEST_ID, "error": "boom"},
    })
    .to_string();
    // auth 传 None：真去拉 auth status 这一支会 panic。
    let platform = platform_with(vec![error_line], None, vec![]);

    let error = quota_with_profile(platform.clone())
        .read()
        .await
        .unwrap_err();

    assert_eq!(
        error,
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "boom")
    );
    assert_eq!(platform.started().len(), 1, "只有引擎那一个进程");
}

// ============================================================ 测试替身

/// 把 `auth …` 那次 `start` 挡成 `Err` 的平台：用来造「auth 拉不起来」。
struct AuthUnavailable {
    inner: Arc<FakePlatform>,
}

impl Platform for AuthUnavailable {
    fn paths(&self) -> &dyn PlatformPaths {
        self.inner.paths()
    }

    fn environment(&self) -> &BTreeMap<String, String> {
        self.inner.environment()
    }

    fn fs(&self) -> &dyn PlatformFileSystem {
        self.inner.fs()
    }

    fn processes(&self) -> &dyn ProcessRunner {
        self
    }
}

#[async_trait]
impl ProcessRunner for AuthUnavailable {
    async fn start(
        &self,
        executable: &str,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>> {
        if arguments.first().map(String::as_str) == Some("auth") {
            return Err(PortError::new("NoSuchExecutable"));
        }
        self.inner
            .processes()
            .start(executable, arguments, working_directory, environment)
            .await
    }
}
