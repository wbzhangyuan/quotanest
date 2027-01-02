use quotanest_desktop::types::{DesktopPreferences, MenuBarItems, MenuBarQuotaPeriod};

#[test]
fn quota_period_save_uses_current_report_availability() {
    use quotanest_desktop::{preferences::validate_menu_bar_quota_period, types::DesktopReport};
    use quotanest_protocol::models::UsageReport;
    let now = "2026-09-29T00:00:00Z".parse().unwrap();
    let mut report = UsageReport::empty(now);
    assert!(validate_menu_bar_quota_period(None, "codex", MenuBarQuotaPeriod::FiveHour).is_err());
    assert!(
        validate_menu_bar_quota_period(Some(&report), "antigravity", MenuBarQuotaPeriod::Weekly)
            .is_err()
    );
    report.quotas.push(
        serde_json::from_value(serde_json::json!({
            "id":"week", "vendor":"antigravity", "label":"周", "remainingPct":50.0,
            "observedAt":"2026-09-29T00:00:00.000000Z", "resetAt":null,
            "windowDurationSeconds":604800, "accountKey":null, "modelFamily":null
        }))
        .unwrap(),
    );
    assert!(
        validate_menu_bar_quota_period(Some(&report), "antigravity", MenuBarQuotaPeriod::Weekly)
            .is_ok()
    );
    assert!(
        validate_menu_bar_quota_period(Some(&report), "antigravity", MenuBarQuotaPeriod::FiveHour)
            .is_err()
    );
    assert_eq!(
        DesktopReport::from_report(&report).menu_bar_quota_options["antigravity"],
        vec![MenuBarQuotaPeriod::Weekly]
    );
    report.quotas[0].account_key = Some("other-account".into());
    assert!(
        validate_menu_bar_quota_period(Some(&report), "antigravity", MenuBarQuotaPeriod::Weekly)
            .is_err()
    );
}

#[test]
fn old_settings_enable_all_columns_without_changing_master_switch() {
    for enabled in [false, true] {
        let value: DesktopPreferences = serde_json::from_value(serde_json::json!({
            "menuBarSummary": enabled
        }))
        .unwrap();
        assert_eq!(value.menu_bar_summary, enabled);
        assert_eq!(value.menu_bar_items.mask(), 7);
        assert_eq!(value.menu_bar_quota_period, MenuBarQuotaPeriod::FiveHour);
        assert!(!value.menu_bar_items.claude_fable);
        assert!(!value.message_push_enabled);
    }
    assert_eq!(DesktopPreferences::default().menu_bar_items.mask(), 7);
    let partial: DesktopPreferences = serde_json::from_value(serde_json::json!({
        "menuBarItems": { "claude": false }
    }))
    .unwrap();
    assert_eq!(partial.menu_bar_items.mask(), 5);
}

#[test]
fn all_column_combinations_survive_json_roundtrip() {
    for (mask, period) in (0..32).flat_map(|mask| {
        [MenuBarQuotaPeriod::FiveHour, MenuBarQuotaPeriod::Weekly].map(|period| (mask, period))
    }) {
        let preferences = DesktopPreferences {
            quota_fetch_enabled: true,
            disabled_agents: Vec::new(),
            widgets: Default::default(),
            notch: Default::default(),
            calendar: Default::default(),
            message_push_enabled: mask & 1 != 0,
            message_push_interval_minutes: 5,
            notifications: Default::default(),
            warning_quota_percent: 20,
            display_rules: Vec::new(),
            time_zone: Some("America/New_York".into()),
            menu_bar_summary: true,
            menu_bar_quota_period: period,
            menu_bar_quota_periods: None,
            popover_items: None,
            dashboard_items: Default::default(),
            menu_bar_items: MenuBarItems {
                codex: mask & 1 != 0,
                claude: mask & 2 != 0,
                today_tokens: mask & 4 != 0,
                claude_fable: mask & 8 != 0,
                antigravity: mask & 16 != 0,
            },
            menu_bar_system_items: Default::default(),
            menu_bar_network_lengths: Default::default(),
            menu_bar_item_spacing: 12,
            menu_bar_order: None,
        };
        let json = serde_json::to_vec(&preferences).unwrap();
        let restored: DesktopPreferences = serde_json::from_slice(&json).unwrap();
        assert_eq!(restored, preferences);
        assert_eq!(
            restored.menu_bar_items.mask(),
            (mask & 15) | ((mask & 16) << 5)
        );
    }
}

/// 偏好文件坏了或读不到都不阻止启动：退回默认值并带出原因（docs/12 C1）。
#[test]
fn broken_or_unreadable_preferences_fall_back_to_defaults_with_a_reason() {
    use quotanest_desktop::preferences::load_preferences;
    let (value, error) = load_preferences(Ok(b"{ not json".to_vec()));
    assert_eq!(value, DesktopPreferences::default());
    assert!(error.as_deref().is_some_and(|e| e.contains("格式错误")));

    let (value, error) = load_preferences(Err(std::io::Error::other("disk gone")));
    assert_eq!(value, DesktopPreferences::default());
    assert!(error.as_deref().is_some_and(|e| e.contains("disk gone")));

    let (value, error) = load_preferences(Err(std::io::Error::from(std::io::ErrorKind::NotFound)));
    assert_eq!(value, DesktopPreferences::default());
    assert_eq!(error, None);

    let (value, error) = load_preferences(Ok(br#"{"menuBarSummary":true}"#.to_vec()));
    assert!(value.menu_bar_summary);
    assert_eq!(error, None);
}

/// 原通用周期在升级时同时保留；分项保存后不再受旧字段影响。
#[test]
fn independent_periods_preserve_legacy_selection_and_roundtrip() {
    use quotanest_desktop::types::MenuBarQuotaPeriods;
    for period in [MenuBarQuotaPeriod::FiveHour, MenuBarQuotaPeriod::Weekly] {
        let legacy = serde_json::json!({ "menuBarQuotaPeriod": period });
        let mut settings: DesktopPreferences = serde_json::from_value(legacy).unwrap();
        assert_eq!(
            settings.quota_periods(),
            MenuBarQuotaPeriods {
                codex: period,
                claude: period,
                antigravity: MenuBarQuotaPeriod::FiveHour,
            }
        );
        settings.menu_bar_quota_periods = Some(MenuBarQuotaPeriods {
            codex: MenuBarQuotaPeriod::FiveHour,
            claude: MenuBarQuotaPeriod::Weekly,
            antigravity: MenuBarQuotaPeriod::Weekly,
        });
        let bytes = serde_json::to_vec(&settings).unwrap();
        let (restored, error) = quotanest_desktop::preferences::load_preferences(Ok(bytes));
        assert!(error.is_none());
        assert_eq!(restored.quota_periods().codex, MenuBarQuotaPeriod::FiveHour);
        assert_eq!(restored.quota_periods().claude, MenuBarQuotaPeriod::Weekly);
        assert_eq!(
            restored.quota_periods().antigravity,
            MenuBarQuotaPeriod::Weekly
        );
    }
    let legacy: DesktopPreferences = serde_json::from_value(serde_json::json!({
        "menuBarQuotaPeriods": { "codex": "weekly", "claude": "fiveHour" }
    }))
    .unwrap();
    assert_eq!(legacy.quota_periods().codex, MenuBarQuotaPeriod::Weekly);
    assert_eq!(
        legacy.quota_periods().antigravity,
        MenuBarQuotaPeriod::FiveHour
    );
}

#[test]
fn push_interval_defaults_validates_and_survives_reload() {
    use quotanest_desktop::preferences::{load_preferences, validate_message_push_interval};
    assert_eq!(
        DesktopPreferences::default().message_push_interval_minutes,
        5
    );
    let (legacy, error) = load_preferences(Ok(br#"{"messagePushEnabled":true}"#.to_vec()));
    assert!(error.is_none());
    assert!(legacy.message_push_enabled);
    assert_eq!(legacy.message_push_interval_minutes, 5);
    assert!(validate_message_push_interval(0).is_err());
    for minutes in [1, 5, 30, 1440, u32::MAX] {
        assert!(validate_message_push_interval(minutes).is_ok());
        let mut value = legacy.clone();
        value.message_push_interval_minutes = minutes;
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
        assert!(error.is_none());
        assert_eq!(restored, value);
    }
    let (restored, error) = load_preferences(Ok(
        br#"{"messagePushIntervalMinutes":0,"menuBarSummary":true}"#.to_vec(),
    ));
    assert_eq!(restored.message_push_interval_minutes, 5);
    assert!(restored.menu_bar_summary);
    assert!(error.unwrap().contains("推送频率"));
    for invalid in ["-1", "1.5", "4294967296", "null", "\"abc\""] {
        let json = format!("{{\"messagePushIntervalMinutes\":{invalid}}}");
        assert!(serde_json::from_str::<DesktopPreferences>(&json).is_err());
    }
}

#[test]
fn warning_quota_defaults_validates_and_recovers_without_losing_other_settings() {
    use quotanest_desktop::preferences::{load_preferences, validate_warning_quota_percent};

    let (legacy, error) = load_preferences(Ok(br#"{"messagePushEnabled":true}"#.to_vec()));
    assert!(error.is_none());
    assert_eq!(legacy.warning_quota_percent, 20);
    assert!(validate_warning_quota_percent(0).is_err());
    assert!(validate_warning_quota_percent(100).is_err());
    for percent in [1, 20, 50, 99] {
        assert!(validate_warning_quota_percent(percent).is_ok());
        let mut value = legacy.clone();
        value.warning_quota_percent = percent;
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
        assert!(error.is_none());
        assert_eq!(restored, value);
    }
    let (restored, error) = load_preferences(Ok(
        br#"{"warningQuotaPercent":100,"messagePushEnabled":true}"#.to_vec(),
    ));
    assert_eq!(restored.warning_quota_percent, 20);
    assert!(restored.message_push_enabled);
    assert!(error.unwrap().contains("预警额度"));
}

#[test]
fn display_rules_validate_and_survive_settings_reload() {
    use quotanest_desktop::preferences::{load_preferences, validate_display_rules, warning_rules};
    use quotanest_desktop::types::DisplayRule;
    let rule = DisplayRule {
        vendor: "claude".into(),
        account_key: Some("known-account".into()),
        email: Some("a@example.com".into()),
        menu_bar: true,
        popover: false,
        text_warning: false,
        message_push: true,
        warning_percent: 20,
        message_push_interval_minutes: Some(15),
        quota_fetch_interval_seconds: Some(90),
    };
    assert!(validate_display_rules(std::slice::from_ref(&rule)).is_ok());
    assert!(validate_display_rules(&[rule.clone(), rule.clone()]).is_err());
    let mut invalid = rule.clone();
    invalid.warning_percent = 100;
    assert!(validate_display_rules(&[invalid]).is_err());
    let mut invalid_interval = rule.clone();
    invalid_interval.message_push_interval_minutes = Some(0);
    assert!(validate_display_rules(&[invalid_interval]).is_err());
    for minutes in [None, Some(1), Some(u32::MAX)] {
        let mut valid_interval = rule.clone();
        valid_interval.message_push_interval_minutes = minutes;
        assert!(validate_display_rules(&[valid_interval]).is_ok());
    }
    let prefs = DesktopPreferences {
        display_rules: vec![rule],
        ..Default::default()
    };
    let (restored, error) = load_preferences(Ok(serde_json::to_vec(&prefs).unwrap()));
    assert!(error.is_none());
    assert_eq!(restored, prefs);
    assert_eq!(
        quotanest_desktop::preferences::quota_fetch_rules(&restored)
            .get(&("claude".into(), Some("known-account".into()))),
        Some(&90)
    );
    for seconds in [0, 1, 59] {
        let mut invalid = restored.display_rules[0].clone();
        invalid.quota_fetch_interval_seconds = Some(seconds);
        assert!(validate_display_rules(&[invalid]).is_err());
    }
    for seconds in [None, Some(60), Some(u32::MAX)] {
        let mut valid = restored.display_rules[0].clone();
        valid.quota_fetch_interval_seconds = seconds;
        assert!(validate_display_rules(&[valid]).is_ok());
    }
    assert_eq!(
        warning_rules(&restored).get(&("claude".into(), Some("known-account".into()))),
        Some(&Some(20))
    );
}

/// 旧偏好文件缺可选字段（这里是规则里的 `email`）时，serde 按 `None` 读入是
/// serde 自己的行为，不用这条用例守；这条真正守的是「缺字段不拖累整份偏好」——
/// `load_preferences` 不会因为某个可选字段缺失就整份回退到默认值，其余字段
/// （`warningQuotaPercent`、规则里的其它字段）原样加载。
#[test]
fn legacy_preferences_missing_an_optional_field_still_load_as_a_whole() {
    use quotanest_desktop::preferences::load_preferences;
    let legacy = br#"{"warningQuotaPercent":30,"displayRules":[{"vendor":"codex","accountKey":"k1","menuBar":true,"popover":true,"textWarning":true,"messagePush":false,"warningPercent":15}]}"#;
    let (restored, error) = load_preferences(Ok(legacy.to_vec()));
    assert!(error.is_none(), "{error:?}");
    assert_eq!(restored.warning_quota_percent, 30);
    assert_eq!(restored.display_rules.len(), 1);
    assert_eq!(restored.display_rules[0].email, None);
    assert_eq!(restored.display_rules[0].quota_fetch_interval_seconds, None);
    assert_eq!(restored.display_rules[0].warning_percent, 15);
    assert_eq!(
        restored.display_rules[0].message_push_interval_minutes,
        None
    );
}

#[test]
fn invalid_rule_preserves_other_rules_and_global_preferences() {
    use quotanest_desktop::preferences::load_preferences;
    let good = serde_json::json!({"vendor":"codex", "accountKey":"a", "warningPercent":35, "menuBar":true,"popover":true,"textWarning":true,"messagePush":false});
    let json = serde_json::json!({"menuBarSummary":true, "warningQuotaPercent":40,
        "displayRules":[good.clone(), {"vendor":"claude", "warningPercent":"broken"},
        {"vendor":"bad!", "warningPercent":20}, good,
        {"vendor":"claude", "accountKey":"b", "warningPercent":25,"menuBar":true,"popover":true,"textWarning":true,"messagePush":false}]});
    let (value, error) = load_preferences(Ok(serde_json::to_vec(&json).unwrap()));
    assert!(value.menu_bar_summary);
    assert_eq!(value.warning_quota_percent, 40);
    assert_eq!(value.display_rules.len(), 2);
    assert_eq!(value.display_rules[0].warning_percent, 35);
    assert_eq!(value.display_rules[1].vendor, "claude");
    assert!(error.unwrap().contains("已跳过"));
}

#[test]
fn dashboard_and_popover_antigravity_defaults_and_quota_fetch_rules() {
    use quotanest_desktop::preferences::{load_preferences, quota_fetch_rules};
    use quotanest_desktop::types::{DashboardItems, DisplayRule, PopoverItems};

    // 旧配置文件缺少 dashboardItems 与 popoverItems.antigravity 时均默认开启。
    let (legacy, error) = load_preferences(Ok(
        br#"{"popoverItems":{"codex":true,"claude":false,"todayTokens":true,"claudeFable":false}}"#
            .to_vec(),
    ));
    assert!(error.is_none(), "{error:?}");
    assert_eq!(
        legacy.dashboard_items,
        DashboardItems {
            codex: true,
            claude: true,
            antigravity: true,
            vendors: Default::default(),
        }
    );
    assert_eq!(
        legacy.popover_items,
        Some(PopoverItems {
            codex: true,
            claude: false,
            antigravity: true,
            today_tokens: true,
            claude_fable: false,
            calendar: true,
            pomodoro: true,
            vendors: Default::default(),
        })
    );

    // 默认注入 antigravity 300s 额度采集间隔；用户显式配置后以用户规则为准。
    assert_eq!(
        quota_fetch_rules(&legacy).get(&("antigravity".into(), None)),
        Some(&300)
    );
    let mut custom = legacy.clone();
    custom.dashboard_items.claude = false;
    custom.display_rules.push(DisplayRule {
        vendor: "antigravity".into(),
        account_key: None,
        email: None,
        menu_bar: true,
        popover: true,
        text_warning: true,
        message_push: false,
        warning_percent: 20,
        message_push_interval_minutes: None,
        quota_fetch_interval_seconds: Some(120),
    });
    let (restored, error) = load_preferences(Ok(serde_json::to_vec(&custom).unwrap()));
    assert!(error.is_none());
    assert!(!restored.dashboard_items.claude);
    assert!(restored.dashboard_items.codex && restored.dashboard_items.antigravity);
    assert_eq!(
        quota_fetch_rules(&restored).get(&("antigravity".into(), None)),
        Some(&120)
    );
}

#[test]
fn recovery_backup_preserves_original_bytes_and_previous_backup() {
    use quotanest_desktop::preferences::backup_invalid_preferences;
    let path = std::env::temp_dir().join(format!(
        "quotanest-recovery-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let original = b"{ invalid settings";
    std::fs::write(&path, original).unwrap();
    let first = backup_invalid_preferences(&path, original).unwrap();
    let second = backup_invalid_preferences(&path, b"second").unwrap();
    assert_ne!(first, second);
    assert_eq!(std::fs::read(first).unwrap(), original);
    assert_eq!(std::fs::read(second).unwrap(), b"second");
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn 默认开启并兼容缺字段旧配置_关闭后写盘重读保留单项设置() {
    use quotanest_desktop::preferences::{load_preferences, write_preferences};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("desktop-settings.json");
    let (fresh, error) = load_preferences(std::fs::read(&path));
    assert!(fresh.quota_fetch_enabled && error.is_none());

    let (mut legacy, error) = load_preferences(Ok(
        br#"{"menuBarItems":{"antigravity":true},"menuBarQuotaPeriods":{"codex":"fiveHour","claude":"fiveHour","antigravity":"weekly"}}"#
            .to_vec(),
    ));
    assert!(legacy.quota_fetch_enabled && error.is_none());
    assert!(legacy.menu_bar_items.antigravity);
    assert_eq!(
        legacy.quota_periods().antigravity,
        MenuBarQuotaPeriod::Weekly
    );

    legacy.quota_fetch_enabled = false;
    write_preferences(&path, &legacy).unwrap();
    let (reloaded, error) = load_preferences(std::fs::read(&path));
    assert!(error.is_none());
    assert_eq!(reloaded, legacy);
}

#[test]
fn menu_order_round_trips_and_repairs_incomplete_legacy_preferences() {
    use quotanest_desktop::system_monitor::column_order;
    assert_eq!(column_order(&[]), [0, 1, 3, 9, 2, 4, 5, 6, 10, 7]);
    let order = column_order(&[7, 8, 7, 6, 99]);
    assert_eq!(order, [7, 6, 0, 1, 3, 9, 2, 4, 5, 10]);
    let prefs = DesktopPreferences {
        menu_bar_order: Some(order.clone()),
        ..Default::default()
    };
    let saved = serde_json::to_vec(&prefs).unwrap();
    let (reloaded, error) = quotanest_desktop::preferences::load_preferences(Ok(saved));
    assert_eq!(error, None);
    assert_eq!(reloaded.menu_bar_order, Some(order));
}

#[test]
fn invalid_order_does_not_reset_other_preferences() {
    let (prefs, warning) = quotanest_desktop::preferences::load_preferences(Ok(
        br#"{"menuBarOrder":"invalid","menuBarItemSpacing":19}"#.to_vec(),
    ));
    assert!(warning.is_some());
    assert_eq!(prefs.menu_bar_item_spacing, 19);
    assert_eq!(prefs.menu_bar_order.unwrap().len(), 10);
}
