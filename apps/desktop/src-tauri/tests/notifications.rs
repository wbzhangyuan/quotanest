use std::time::{Duration, Instant};

use chrono::Utc;
use quotanest_desktop::notifications::{
    DispatchDecision, MAX_PLUGIN_NOTIFICATIONS_PER_MINUTE, NotificationEngine,
    normalize_preferences, quota_event_to_request, validate_request,
};
use quotanest_desktop::types::{
    DesktopPreferences, DisplayRule, NotificationAccess, NotificationPreferences,
    NotificationRequest, NotificationSeverity,
};
use quotanest_protocol::messages::{HudEvent, HudEventKind};

fn sample_request(title: &str) -> NotificationRequest {
    NotificationRequest {
        title: title.into(),
        body: "剩余 15%".into(),
        severity: NotificationSeverity::Warning,
        dedupe_key: Some("quota:codex:5h:low".into()),
        cooldown_minutes: Some(5),
    }
}

#[test]
fn request_validation_enforces_bounds() {
    assert!(validate_request(&sample_request("Codex 额度偏低")).is_ok());
    assert!(validate_request(&sample_request("   ")).is_err());
    assert!(validate_request(&sample_request(&"a".repeat(121))).is_err());
    assert!(
        validate_request(&NotificationRequest {
            body: "x".repeat(501),
            ..sample_request("有效标题")
        })
        .is_err()
    );
    assert!(
        validate_request(&NotificationRequest {
            dedupe_key: Some(" ".into()),
            ..sample_request("有效标题")
        })
        .is_err()
    );
    assert!(
        validate_request(&NotificationRequest {
            cooldown_minutes: Some(0),
            ..sample_request("有效标题")
        })
        .is_err()
    );
}

#[test]
fn normalize_preferences_deduplicates_and_rejects_invalid_plugin_ids() {
    let normalized = normalize_preferences(NotificationPreferences {
        native_enabled: true,
        muted_plugins: vec!["usage".into(), "usage".into(), "pomodoro".into()],
    })
    .unwrap();
    assert_eq!(normalized.muted_plugins, vec!["pomodoro", "usage"]);

    assert!(
        normalize_preferences(NotificationPreferences {
            native_enabled: true,
            muted_plugins: vec!["../bad".into()],
        })
        .is_err()
    );
}

#[test]
fn engine_applies_global_switch_mute_cooldown_escalation_and_burst_limit() {
    let mut engine = NotificationEngine::default();
    let mut prefs = DesktopPreferences::default();
    let base = Instant::now();
    let req = sample_request("Codex 额度偏低");

    // 全局关闭时拦截。
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base),
        DispatchDecision::Suppress(_)
    ));

    // 开启全局后放行，但关闭本机通道时拦截。
    prefs.message_push_enabled = true;
    prefs.notifications.native_enabled = false;
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base),
        DispatchDecision::Suppress(_)
    ));

    // 插件被静音时拦截。
    prefs.notifications.native_enabled = true;
    prefs.notifications.muted_plugins = vec!["usage".into()];
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base),
        DispatchDecision::Suppress(_)
    ));

    // 取消静音后放行，并在 5 分钟冷却期内合并重复键。
    prefs.notifications.muted_plugins.clear();
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base),
        DispatchDecision::Deliver { .. }
    ));
    engine.mark_delivered(
        "usage",
        req.dedupe_key.as_deref(),
        NotificationSeverity::Warning,
        base,
    );
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base + Duration::from_secs(120)),
        DispatchDecision::Suppress(_)
    ));

    // 同键升级为 Critical（耗尽）突破非 Critical 冷却。
    let critical = NotificationRequest {
        severity: NotificationSeverity::Critical,
        ..req.clone()
    };
    assert!(matches!(
        engine.evaluate("usage", &critical, &prefs, base + Duration::from_secs(120)),
        DispatchDecision::Deliver { .. }
    ));

    // 超过冷却期后恢复放行。
    assert!(matches!(
        engine.evaluate("usage", &req, &prefs, base + Duration::from_secs(301)),
        DispatchDecision::Deliver { .. }
    ));

    // 单插件每分钟突发频控上限保护。
    let burst_start = base + Duration::from_secs(600);
    let burst_req = NotificationRequest {
        dedupe_key: None,
        ..req
    };
    for i in 0..MAX_PLUGIN_NOTIFICATIONS_PER_MINUTE {
        let now = burst_start + Duration::from_secs(i as u64);
        assert!(matches!(
            engine.evaluate("pomodoro", &burst_req, &prefs, now),
            DispatchDecision::Deliver { .. }
        ));
        engine.mark_delivered("pomodoro", None, NotificationSeverity::Warning, now);
    }
    assert!(matches!(
        engine.evaluate(
            "pomodoro",
            &burst_req,
            &prefs,
            burst_start + Duration::from_secs(30)
        ),
        DispatchDecision::Suppress(_)
    ));
}

#[test]
fn quota_event_mapping_respects_rule_and_ignores_turns() {
    let mut prefs = DesktopPreferences {
        message_push_enabled: true,
        message_push_interval_minutes: 10,
        ..DesktopPreferences::default()
    };
    let turn_event = HudEvent {
        kind: HudEventKind::TurnCompleted,
        vendor: "codex".into(),
        at: Utc::now(),
        title: "任务完成".into(),
        body: None,
        session_id: Some("s1".into()),
    };
    assert!(quota_event_to_request(&turn_event, &prefs, None).is_none());

    let low_event = HudEvent {
        kind: HudEventKind::QuotaLow,
        vendor: "codex".into(),
        at: Utc::now(),
        title: "5 小时".into(),
        body: Some("剩余 18%".into()),
        session_id: None,
    };
    let mapped = quota_event_to_request(&low_event, &prefs, None).unwrap();
    assert_eq!(mapped.severity, NotificationSeverity::Warning);
    assert_eq!(mapped.cooldown_minutes, Some(10));
    assert!(mapped.title.contains("Codex"));

    // 账号规则关闭推送时跳过。
    prefs.display_rules.push(DisplayRule {
        vendor: "codex".into(),
        account_key: None,
        email: None,
        menu_bar: true,
        popover: true,
        text_warning: true,
        message_push: false,
        warning_percent: 20,
        message_push_interval_minutes: Some(3),
        quota_fetch_interval_seconds: None,
    });
    assert!(quota_event_to_request(&low_event, &prefs, None).is_none());

    // 规则开启推送且覆写冷却分钟时生效。
    prefs.display_rules[0].message_push = true;
    let mapped_custom = quota_event_to_request(&low_event, &prefs, None).unwrap();
    assert_eq!(mapped_custom.cooldown_minutes, Some(3));
    prefs.display_rules[0].account_key = Some("acct-a".into());
    prefs.display_rules[0].message_push = false;
    assert!(quota_event_to_request(&low_event, &prefs, Some("acct-a")).is_none());
    let other = quota_event_to_request(&low_event, &prefs, Some("acct-b")).unwrap();
    assert_eq!(other.cooldown_minutes, Some(10));
    prefs.display_rules[0].message_push = true;
    let own = quota_event_to_request(&low_event, &prefs, Some("acct-a")).unwrap();
    assert_eq!(own.cooldown_minutes, Some(3));
    assert_ne!(own.dedupe_key, other.dedupe_key);
    assert!(!own.dedupe_key.unwrap().contains("acct-a"));
}

#[tokio::test]
async fn native_notification_status_degrades_safely_outside_app_bundle() {
    // 单元测试进程并非 .app bundle，不应触发 macOS UNUserNotificationCenter 崩溃。
    let status = quotanest_desktop::platform::native_notification_status(false).await;
    if !status.supported {
        assert_eq!(status.access, NotificationAccess::Unsupported);
    }
}
