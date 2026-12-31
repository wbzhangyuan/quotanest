use axum::{
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode},
};
use quotanest_core::domain::compact_summary::{CompactAgent, CompactSummary, STALE_AFTER_SECONDS};
use quotanest_desktop::presentations::{WidgetSummary, widget_response};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn widget_bridge_exposes_only_summary_and_rejects_browser_origins() {
    let state = Arc::new(Mutex::new(WidgetSummary {
        widgets: Default::default(),
        quota_fetch_enabled: false,
        time_zone: Some("Asia/Shanghai".into()),
        summary: CompactSummary {
            codex: CompactAgent::default(),
            claude: CompactAgent::default(),
            antigravity: None,
            other_today_tokens: None,
            stale_after_seconds: STALE_AFTER_SECONDS,
        },
    }));
    let mut headers = HeaderMap::new();
    headers.insert("host", HeaderValue::from_static("127.0.0.1:47832"));
    let response = widget_response(State(Arc::clone(&state)), headers.clone()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(
        !response
            .headers()
            .contains_key("access-control-allow-origin")
    );
    let body = axum::body::to_bytes(response.into_body(), 16384)
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let keys: Vec<_> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "claude",
            "codex",
            "quotaFetchEnabled",
            "staleAfterSeconds",
            "timeZone",
            "widgets"
        ]
    );
    assert_eq!(value["quotaFetchEnabled"], false);
    let codex_keys: Vec<_> = value["codex"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        codex_keys,
        ["fableWeekly", "short", "todayTokens", "weekly"]
    );
    headers.insert("origin", HeaderValue::from_static("https://example.com"));
    assert_eq!(
        widget_response(State(Arc::clone(&state)), headers.clone())
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    headers.remove("origin");
    headers.insert("host", HeaderValue::from_static("example.com:47832"));
    assert_eq!(
        widget_response(State(state), headers).await.status(),
        StatusCode::FORBIDDEN
    );
}
