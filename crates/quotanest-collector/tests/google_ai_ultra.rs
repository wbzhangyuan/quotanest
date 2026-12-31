//! Google AI Ultra 第三方月度额度解析、凭据隔离、自动刷新与容错测试。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{TimeDelta, TimeZone, Utc};
use quotanest_collector::agents::google_ai_ultra::{
    GOOGLE_AI_ULTRA_QUOTA_URL, GoogleAiUltraAdapter, RELOGIN_HINT, parse_google_ai_ultra_quota,
    parse_pi_google_ai_ultra_auth,
};
use quotanest_core::domain::{
    QuotaErrorKind, USAGE_SHARE_MODEL_FAMILY_PREFIX, normalize_quota, quota_alerts,
};
use quotanest_core::ports::{AgentAdapter, Clock, Platform};
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use serde_json::json;

fn fixed_clock(now: chrono::DateTime<Utc>) -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(now))
}

#[test]
fn 解析正常月度剩余百分比重置时间与模型已用降序占比() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let payload = json!({
        "remainingPercentage": 0.7,
        "resetTime": "2027-01-01T08:00:00Z",
        "modelUsages": [
            { "modelId": "gemini-4-hydrogen", "usedPercentage": 15.2 },
            { "modelId": "gemini-4-neon", "usedPercentage": 84.8 }
        ]
    });

    let reading = parse_google_ai_ultra_quota(&payload, now).expect("应成功解析合法响应");
    assert_eq!(reading.observed_at, now);
    assert_eq!(reading.plan.as_deref(), Some("Google AI Ultra (第三方)"));
    assert_eq!(reading.windows.len(), 3);

    // 主窗口：月度剩余 0.7% -> 已用 99.3%（保留 1 位小数）
    let primary = &reading.windows[0];
    assert_eq!(primary.id, "monthly");
    assert!((primary.used_percent - 99.3).abs() < 1e-6);
    assert_eq!(
        primary.resets_at,
        Some(Utc.with_ymd_and_hms(2027, 1, 1, 8, 0, 0).unwrap())
    );
    assert_eq!(primary.window_duration, Some(TimeDelta::days(30)));
    assert!(primary.scope.model_family.is_none());

    // modelUsages 按 usedPercentage 降序排列：neon (84.8) 在 hydrogen (15.2) 之前
    let first_share = &reading.windows[1];
    assert_eq!(
        first_share.scope.model_family.as_deref(),
        Some("usage-share:gemini-4-neon")
    );
    assert_eq!(
        first_share.scope.model_display_name.as_deref(),
        Some("gemini-4-neon")
    );
    assert!((first_share.used_percent - 84.8).abs() < 1e-6);

    let second_share = &reading.windows[2];
    assert_eq!(
        second_share.scope.model_family.as_deref(),
        Some("usage-share:gemini-4-hydrogen")
    );
    assert!((second_share.used_percent - 15.2).abs() < 1e-6);

    // 经 core 归一化后仍保持主窗口在前、模型占比降序在后，且占比行不进 samples、不触发告警
    let normalized = normalize_quota("google-ai-ultra", &reading, "secret");
    assert_eq!(normalized.windows.len(), 3);
    assert_eq!(normalized.windows[0].id, "google-ai-ultra:monthly");
    assert!((normalized.windows[0].remaining_pct - 0.7).abs() < 1e-6);
    assert_eq!(normalized.windows[1].label, "gemini-4-neon");
    assert!(
        normalized.windows[1]
            .model_family
            .as_deref()
            .is_some_and(|f| f.starts_with(USAGE_SHARE_MODEL_FAMILY_PREFIX))
    );
    assert_eq!(normalized.windows[2].label, "gemini-4-hydrogen");
    // 只有主窗口进入 samples
    assert_eq!(normalized.samples.len(), 1);
    assert_eq!(normalized.samples[0].window_id, "google-ai-ultra:monthly");

    // 即使 neon 已用占比 84.8%（remaining_pct=15.2 <= 20），也不为 usage-share 触发告警
    let alerts = quota_alerts(&normalized.windows, &Default::default(), &[20.0, 0.0]);
    assert_eq!(alerts.events.len(), 1);
    assert_eq!(alerts.events[0].vendor, "google-ai-ultra");
    assert_eq!(alerts.events[0].title, "30 天");
}

#[test]
fn 百分比夹紧零到一百并保留一位小数() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();

    let below_zero = parse_google_ai_ultra_quota(&json!({ "remainingPercentage": -12.4 }), now)
        .expect("越界值应夹紧");
    assert_eq!(below_zero.windows[0].used_percent, 100.0);

    let above_hundred = parse_google_ai_ultra_quota(&json!({ "remainingPercentage": 135.9 }), now)
        .expect("越界值应夹紧");
    assert_eq!(above_hundred.windows[0].used_percent, 0.0);

    let fractional = parse_google_ai_ultra_quota(&json!({ "remainingPercentage": 33.34 }), now)
        .expect("小数应保留 1 位");
    assert_eq!(fractional.windows[0].used_percent, 66.7);
}

#[test]
fn 空对象或缺少_remaining_percentage_返回错误而非伪造百分比() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();

    let empty_err = parse_google_ai_ultra_quota(&json!({}), now).unwrap_err();
    assert_eq!(empty_err.kind, QuotaErrorKind::NoPlanQuota);

    let missing_err = parse_google_ai_ultra_quota(
        &json!({
            "resetTime": "2027-01-01T08:00:00Z",
            "modelUsages": [{ "modelId": "gemini-4-neon", "usedPercentage": 84.8 }]
        }),
        now,
    )
    .unwrap_err();
    assert_eq!(missing_err.kind, QuotaErrorKind::NoPlanQuota);

    let null_err =
        parse_google_ai_ultra_quota(&json!({ "remainingPercentage": null }), now).unwrap_err();
    assert_eq!(null_err.kind, QuotaErrorKind::NoPlanQuota);

    let wrong_type_err =
        parse_google_ai_ultra_quota(&json!({ "remainingPercentage": "0.7" }), now).unwrap_err();
    assert_eq!(wrong_type_err.kind, QuotaErrorKind::EngineFailed);
}

#[test]
fn 凭据解析与付费_api_key_及其他渠道严格隔离() {
    // 缺少 google-ai-ultra 键
    let err = parse_pi_google_ai_ultra_auth(r#"{"anthropic":{"type":"oauth","access":"a"}}"#)
        .unwrap_err();
    assert_eq!(err.kind, QuotaErrorKind::NotLoggedIn);
    assert_eq!(err.detail.as_deref(), Some(RELOGIN_HINT));

    // api_key 类型必须拒绝，不与付费 GEMINI_API_KEY 混用
    let err = parse_pi_google_ai_ultra_auth(
        r#"{"google-ai-ultra":{"type":"api_key","key":"AIza-paid-key"}}"#,
    )
    .unwrap_err();
    assert_eq!(err.kind, QuotaErrorKind::NotLoggedIn);

    // 正常 OAuth 条目（毫秒时间戳）
    let cred = parse_pi_google_ai_ultra_auth(
        r#"{"google-ai-ultra":{"type":"oauth","access":"tok_secret_123","expires":1797405112744}}"#,
    )
    .expect("应解析 OAuth 条目");
    assert_eq!(cred.access.as_deref(), Some("tok_secret_123"));
    assert!(cred.expires_at.is_some());
    // Debug 输出绝不泄露明文 token
    let debug_str = format!("{cred:?}");
    assert!(!debug_str.contains("tok_secret_123"));
}

#[tokio::test]
async fn 未登录或仅设置_gemini_api_key_时保持安静不误报() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/test")
            .env("GEMINI_API_KEY", "AIza-should-never-be-read")
            .file(
                "/home/test/.pi/agent/auth.json",
                r#"{"openai":{"type":"oauth"}}"#,
            )
            .build(),
    );

    let adapter = GoogleAiUltraAdapter::new(fixed_clock(now));
    assert!(adapter.supports_quota());
    assert!(
        adapter
            .detect(&platform)
            .await
            .expect("探测不应失败")
            .is_none()
    );
}

#[tokio::test]
async fn 使用有效缓存令牌通过_curl_标准输入查询额度且命令行不暴露令牌() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let future_ms = (now + TimeDelta::hours(2)).timestamp_millis();
    let secret_token = "ya29.ultra-secret-token-never-expose";

    let curl_proc = ScriptedProcess::builder()
        .stdout_lines([
            r#"{"remainingPercentage":0.7,"resetTime":"2027-01-01T08:00:00Z","modelUsages":[{"modelId":"gemini-4-hydrogen","usedPercentage":15.2},{"modelId":"gemini-4-neon","usedPercentage":84.8}]}"#,
            "200",
        ])
        .exit_code(0)
        .build();

    let platform = FakePlatform::builder()
        .home("/home/test")
        .file("/usr/bin/curl", "")
        .file(
            "/home/test/.pi/agent/auth.json",
            format!(
                r#"{{"google-ai-ultra":{{"type":"oauth","access":"{secret_token}","expires":{future_ms}}}}}"#
            ),
        )
        .fixed_script("/usr/bin/curl", curl_proc.clone())
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let adapter = GoogleAiUltraAdapter::new(fixed_clock(now));
    let install = adapter
        .detect(&platform_arc)
        .await
        .expect("探测不应失败")
        .expect("应检测到 google-ai-ultra");
    assert!(adapter.activity(&install, &platform_arc).is_none());

    let reading = adapter
        .quota(&install, &platform_arc)
        .expect("应具备额度能力")
        .read()
        .await
        .expect("应成功读取额度");

    assert_eq!(reading.windows.len(), 3);
    assert_eq!(reading.windows[0].id, "monthly");
    assert!((reading.windows[0].used_percent - 99.3).abs() < 1e-6);
    assert_eq!(
        reading.windows[1].scope.model_family.as_deref(),
        Some("usage-share:gemini-4-neon")
    );

    // 验证命令行参数中绝不含明文 token，仅经 stdin 传递给 curl --config -
    let argv = curl_proc.arguments().expect("curl 应被调用");
    assert!(argv.iter().all(|arg| !arg.contains(secret_token)));
    let stdin = curl_proc.stdin_lines();
    assert!(
        stdin
            .iter()
            .any(|line| line.contains(GOOGLE_AI_ULTRA_QUOTA_URL))
    );
    assert!(
        stdin
            .iter()
            .any(|line| line.contains(&format!("Authorization: Bearer {secret_token}")))
    );
}

#[tokio::test]
async fn 缓存令牌过期时自动调用_pi_auth_刷新并成功获取额度() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let expired_ms = (now - TimeDelta::minutes(10)).timestamp_millis();
    let fresh_token = "ya29.refreshed-token-value";

    let pi_proc = ScriptedProcess::builder()
        .stdout_lines([fresh_token])
        .exit_code(0)
        .build();
    let curl_proc = ScriptedProcess::builder()
        .stdout_lines([
            r#"{"remainingPercentage":42.5,"resetTime":"2027-01-01T08:00:00Z"}"#,
            "200",
        ])
        .exit_code(0)
        .build();

    let platform = FakePlatform::builder()
        .home("/home/test")
        .file("/usr/bin/curl", "")
        .file("/opt/homebrew/bin/pi", "")
        .file(
            "/home/test/.pi/agent/auth.json",
            format!(
                r#"{{"google-ai-ultra":{{"type":"oauth","access":"ya29.stale","expires":{expired_ms}}}}}"#
            ),
        )
        .fixed_script("/opt/homebrew/bin/pi", pi_proc.clone())
        .fixed_script("/usr/bin/curl", curl_proc.clone())
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let adapter = GoogleAiUltraAdapter::new(fixed_clock(now));
    let install = adapter
        .detect(&platform_arc)
        .await
        .expect("探测不应失败")
        .expect("即使 token 过期也应检测到登录条目以便自动刷新");

    let reading = adapter
        .quota(&install, &platform_arc)
        .unwrap()
        .read()
        .await
        .expect("自动刷新后应成功读取");
    assert!((reading.windows[0].used_percent - 57.5).abs() < 1e-6);

    let pi_args = pi_proc
        .arguments()
        .expect("应调用 pi auth print-bearer-token");
    assert_eq!(
        pi_args,
        vec![
            "auth",
            "print-bearer-token",
            "--provider",
            "google-ai-ultra"
        ]
    );
    assert!(
        curl_proc
            .stdin_lines()
            .iter()
            .any(|line| line.contains(fresh_token))
    );
}

#[tokio::test]
async fn 授权过期刷新失败时返回中文重新登录提示且不泄露明文令牌() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let expired_ms = (now - TimeDelta::days(8)).timestamp_millis();
    let leaked_candidate = "ya29.should-never-appear-in-error";

    let pi_proc = ScriptedProcess::builder()
        .stderr_lines([format!("invalid_grant for {leaked_candidate}")])
        .exit_code(1)
        .build();

    let platform = FakePlatform::builder()
        .home("/home/test")
        .file("/usr/bin/curl", "")
        .file("/opt/homebrew/bin/pi", "")
        .file(
            "/home/test/.pi/agent/auth.json",
            format!(
                r#"{{"google-ai-ultra":{{"type":"oauth","access":"{leaked_candidate}","expires":{expired_ms}}}}}"#
            ),
        )
        .fixed_script("/opt/homebrew/bin/pi", pi_proc)
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let adapter = GoogleAiUltraAdapter::new(fixed_clock(now));
    let install = adapter.detect(&platform_arc).await.unwrap().unwrap();
    let err = adapter
        .quota(&install, &platform_arc)
        .unwrap()
        .read()
        .await
        .unwrap_err();

    assert_eq!(err.kind, QuotaErrorKind::NotLoggedIn);
    assert_eq!(err.detail.as_deref(), Some(RELOGIN_HINT));
    assert!(!err.to_string().contains(leaked_candidate));
}

#[tokio::test]
async fn 缓存令牌遇_http_401_自动刷新重试_http_非_200_按错误返回() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 6, 0, 0).unwrap();
    let future_ms = (now + TimeDelta::hours(2)).timestamp_millis();

    // 场景 1：缓存 token 返回 401 -> 自动刷新 -> 第二次 curl 返回 200
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_for_curl = Arc::clone(&calls);
    let pi_proc = ScriptedProcess::builder()
        .stdout_lines(["ya29.new-after-401"])
        .exit_code(0)
        .build();

    let platform = FakePlatform::builder()
        .home("/home/test")
        .file("/usr/bin/curl", "")
        .file("/opt/homebrew/bin/pi", "")
        .file(
            "/home/test/.pi/agent/auth.json",
            format!(
                r#"{{"google-ai-ultra":{{"type":"oauth","access":"ya29.old-401","expires":{future_ms}}}}}"#
            ),
        )
        .fixed_script("/opt/homebrew/bin/pi", pi_proc)
        .script(
            "/usr/bin/curl",
            Arc::new(move |_| {
                let n = calls_for_curl.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    ScriptedProcess::builder()
                        .stdout_lines([r#"{"error":"UNAUTHENTICATED"}"#, "401"])
                        .exit_code(0)
                        .build()
                } else {
                    ScriptedProcess::builder()
                        .stdout_lines([r#"{"remainingPercentage":88.0}"#, "200"])
                        .exit_code(0)
                        .build()
                }
            }),
        )
        .build();
    let platform_arc: Arc<dyn Platform> = Arc::new(platform);

    let adapter = GoogleAiUltraAdapter::new(fixed_clock(now));
    let install = adapter.detect(&platform_arc).await.unwrap().unwrap();
    let reading = adapter
        .quota(&install, &platform_arc)
        .unwrap()
        .read()
        .await
        .expect("401 后刷新重试应成功");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(reading.windows[0].used_percent, 12.0);

    // 场景 2：HTTP 500 -> EngineFailed("http 500")，绝不伪造额度
    let curl_500 = ScriptedProcess::builder()
        .stdout_lines([r#"{"error":"INTERNAL"}"#, "500"])
        .exit_code(0)
        .build();
    let platform_500: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/test")
            .file("/usr/bin/curl", "")
            .file(
                "/home/test/.pi/agent/auth.json",
                format!(
                    r#"{{"google-ai-ultra":{{"type":"oauth","access":"ya29.ok","expires":{future_ms}}}}}"#
                ),
            )
            .fixed_script("/usr/bin/curl", curl_500)
            .build(),
    );
    let install_500 = adapter.detect(&platform_500).await.unwrap().unwrap();
    let err_500 = adapter
        .quota(&install_500, &platform_500)
        .unwrap()
        .read()
        .await
        .unwrap_err();
    assert_eq!(err_500.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(err_500.detail.as_deref(), Some("http 500"));

    // 场景 3：HTTP 200 返回空对象 {} -> NoPlanQuota，不伪造 0% / 100%
    let curl_empty = ScriptedProcess::builder()
        .stdout_lines(["{}", "200"])
        .exit_code(0)
        .build();
    let platform_empty: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .home("/home/test")
            .file("/usr/bin/curl", "")
            .file(
                "/home/test/.pi/agent/auth.json",
                format!(
                    r#"{{"google-ai-ultra":{{"type":"oauth","access":"ya29.ok","expires":{future_ms}}}}}"#
                ),
            )
            .fixed_script("/usr/bin/curl", curl_empty)
            .build(),
    );
    let install_empty = adapter.detect(&platform_empty).await.unwrap().unwrap();
    let err_empty = adapter
        .quota(&install_empty, &platform_empty)
        .unwrap()
        .read()
        .await
        .unwrap_err();
    assert_eq!(err_empty.kind, QuotaErrorKind::NoPlanQuota);
}
