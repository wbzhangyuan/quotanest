//! Gemini App 桥接快照读写、窗口翻译、过期归零与适配器探测测试。

use std::sync::Arc;

use chrono::{TimeZone, Utc};
use quotanest_collector::agents::gemini_app::{
    GEMINI_APP_BRIDGE_FILE_ENV, GeminiAppAdapter, GeminiAppBridgePayload, GeminiAppBridgePool,
    parse_gemini_app_bridge_snapshot, write_gemini_app_bridge_snapshot,
};
use quotanest_core::domain::QuotaErrorKind;
use quotanest_core::ports::{AgentAdapter, Clock, Platform};
use quotanest_core::testing::{FakePlatform, FixedClock};

fn fixed_clock(now: chrono::DateTime<Utc>) -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(now))
}

#[test]
fn 解析五小时每周与超额窗口并归一化订阅档位() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 2, 0, 0).unwrap();
    let json = r#"{
        "fetchedAt": "2026-12-16T01:58:00Z",
        "tier": "TIER1",
        "pools": [
            {
                "poolType": "GXU_WEEKLY",
                "percentageUsed": 0.125,
                "windowRefreshesAt": "2026-12-22T02:00:00Z"
            },
            {
                "poolType": "GXU_FIVE_HOURLY",
                "percentageUsed": 0.42,
                "windowRefreshesAt": "2026-12-16T06:30:00Z"
            },
            {
                "poolType": "BOUNDED_CAP_DAILY",
                "percentageUsed": 0.0,
                "windowRefreshesAt": null
            },
            {
                "poolType": "OVERAGE_CREDITS",
                "percentageUsed": 0.1,
                "windowRefreshesAt": null
            }
        ]
    }"#;

    let reading = parse_gemini_app_bridge_snapshot(json, now).expect("应成功解析快照");
    assert_eq!(
        reading.observed_at,
        Utc.with_ymd_and_hms(2026, 12, 16, 1, 58, 0).unwrap()
    );
    assert_eq!(reading.plan.as_deref(), Some("Google AI Pro"));
    assert_eq!(reading.windows.len(), 4);

    // 5 小时通用窗口在前，每周在次，每日上限与超额在后。
    assert_eq!(reading.windows[0].id, "five-hour");
    assert!((reading.windows[0].used_percent - 42.0).abs() < 1e-6);
    assert!(reading.windows[0].scope.model_family.is_none());

    assert_eq!(reading.windows[1].id, "weekly");
    assert!((reading.windows[1].used_percent - 12.5).abs() < 1e-6);
    assert!(reading.windows[1].scope.model_family.is_none());

    assert_eq!(reading.windows[2].id, "daily-cap");
    assert_eq!(
        reading.windows[2].scope.model_family.as_deref(),
        Some("daily-cap")
    );
    assert_eq!(
        reading.windows[2].scope.model_display_name.as_deref(),
        Some("每日上限")
    );

    assert_eq!(reading.windows[3].id, "overage-credits");
    assert_eq!(
        reading.windows[3].scope.model_family.as_deref(),
        Some("overage-credits")
    );
}

#[test]
fn 窗口重置时间已过时自动归零() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 8, 0, 0).unwrap();
    let json = r#"{
        "fetchedAt": "2026-12-16T02:00:00Z",
        "tier": "TIER2",
        "pools": [
            {
                "poolType": "GXU_FIVE_HOURLY",
                "percentageUsed": 0.78,
                "windowRefreshesAt": "2026-12-16T07:00:00Z"
            },
            {
                "poolType": "GXU_WEEKLY",
                "percentageUsed": 0.30,
                "windowRefreshesAt": "2026-12-22T02:00:00Z"
            }
        ]
    }"#;

    let reading = parse_gemini_app_bridge_snapshot(json, now).expect("应成功解析");
    assert_eq!(reading.plan.as_deref(), Some("Google AI Ultra"));
    assert_eq!(reading.windows[0].id, "five-hour");
    assert!((reading.windows[0].used_percent - 0.0).abs() < 1e-6);
    assert_eq!(reading.windows[1].id, "weekly");
    assert!((reading.windows[1].used_percent - 30.0).abs() < 1e-6);
}

#[test]
fn 区分未登录限流与一般错误() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 2, 0, 0).unwrap();

    let signed_out = r#"{"fetchedAt":"2026-12-16T02:00:00Z","signedOut":true,"pools":[]}"#;
    let err = parse_gemini_app_bridge_snapshot(signed_out, now).unwrap_err();
    assert_eq!(err.kind, QuotaErrorKind::NotLoggedIn);

    let limited = r#"{"fetchedAt":"2026-12-16T02:00:00Z","rateLimited":true,"pools":[]}"#;
    let err = parse_gemini_app_bridge_snapshot(limited, now).unwrap_err();
    assert_eq!(err.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(err.detail.as_deref(), Some("rate limited (HTTP 429)"));

    let failed = r#"{"fetchedAt":"2026-12-16T02:00:00Z","error":"bundle changed","pools":[]}"#;
    let err = parse_gemini_app_bridge_snapshot(failed, now).unwrap_err();
    assert_eq!(err.kind, QuotaErrorKind::EngineFailed);
}

#[tokio::test]
async fn 适配器仅在桥接快照存在时被检测到并可读出额度() {
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 2, 0, 0).unwrap();
    let adapter = GeminiAppAdapter::new(fixed_clock(now));
    assert!(adapter.supports_quota());

    // 未收到桥接快照时不误报安装。
    let empty_platform: Arc<dyn Platform> = Arc::new(FakePlatform::builder().build());
    assert!(
        adapter
            .detect(&empty_platform)
            .await
            .expect("探测不报错")
            .is_none()
    );

    // 存在桥接快照时自动探测并可读出额度，且无本地活动采集。
    let snapshot_path = "/tmp/fake-gemini-app-usage.json";
    let body = r#"{
        "fetchedAt": "2026-12-16T01:59:00Z",
        "tier": "TIER1",
        "pools": [
            {"poolType": "GXU_FIVE_HOURLY", "percentageUsed": 0.18, "windowRefreshesAt": "2026-12-16T06:59:00Z"},
            {"poolType": "GXU_WEEKLY", "percentageUsed": 0.04, "windowRefreshesAt": "2026-12-23T01:59:00Z"}
        ]
    }"#;
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .env(GEMINI_APP_BRIDGE_FILE_ENV, snapshot_path)
            .file(snapshot_path, body)
            .build(),
    );

    let install = adapter
        .detect(&platform)
        .await
        .expect("探测成功")
        .expect("应检测到 Gemini App 桥接来源");
    assert!(adapter.activity(&install, &platform).is_none());
    let quota = adapter
        .quota(&install, &platform)
        .expect("应具备额度读取能力");
    let reading = quota.read().await.expect("应能读出额度");
    assert_eq!(reading.windows.len(), 2);
    assert_eq!(reading.windows[0].id, "five-hour");
    assert!((reading.windows[0].used_percent - 18.0).abs() < 1e-6);
}

#[test]
fn 原子写入桥接快照并可原样回读() {
    let dir = tempfile::TempDir::new().expect("建得出临时目录");
    let path = dir.path().join("bridges/gemini-app-usage.json");
    let payload = GeminiAppBridgePayload {
        fetched_at: "2026-12-16T02:00:00Z".to_string(),
        tier: Some("TIER1".to_string()),
        pools: vec![GeminiAppBridgePool {
            pool_type: "GXU_FIVE_HOURLY".to_string(),
            percentage_used: Some(0.35),
            window_refreshes_at: Some("2026-12-16T07:00:00Z".to_string()),
        }],
        error: None,
        signed_out: false,
        rate_limited: false,
    };

    write_gemini_app_bridge_snapshot(&path, &payload).expect("应成功原子写入");
    let text = std::fs::read_to_string(&path).expect("应读回快照");
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 2, 1, 0).unwrap();
    let reading = parse_gemini_app_bridge_snapshot(&text, now).expect("应能解析落盘快照");
    assert_eq!(reading.windows.len(), 1);
    assert!((reading.windows[0].used_percent - 35.0).abs() < 1e-6);
}
