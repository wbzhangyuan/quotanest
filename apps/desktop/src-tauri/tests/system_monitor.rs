use quotanest_core::domain::{
    compact_summary::{SummaryContext, compact_summary},
    system_monitor::SystemSnapshot,
};
use quotanest_desktop::{
    system_monitor::{menu_content, taskbar_gap},
    types::{DesktopPreferences, SystemMonitorItems},
};

#[test]
fn antigravity_menu_column_preserves_system_slots_and_uses_the_selected_quota() {
    use quotanest_core::domain::compact_summary::{CompactAgent, CompactWindow, QuotaLevel};
    use quotanest_desktop::types::MenuBarQuotaPeriod;

    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let mut summary = compact_summary(
        None,
        &SummaryContext {
            now,
            today_start: now,
            thresholds: &[],
            default_window_ids: &[],
        },
    );
    summary.antigravity = Some(CompactAgent {
        weekly: Some(CompactWindow {
            remaining_pct: 18.0,
            remaining_pct_int: 18,
            level: QuotaLevel::Low,
            observed_at: 0,
            reset_at: None,
            stale: true,
        }),
        ..Default::default()
    });
    let mut prefs = DesktopPreferences {
        menu_bar_summary: true,
        ..Default::default()
    };
    prefs.menu_bar_system_items.download = true;
    let system = SystemSnapshot::default();
    let hidden = menu_content(&summary, &prefs, &system);
    assert_eq!(hidden.mask & (1 << 9), 0);
    assert!(!hidden.tooltip.contains("Antigravity"));
    prefs.menu_bar_items.antigravity = true;
    let shown = menu_content(&summary, &prefs, &system);
    assert_eq!(shown.mask, hidden.mask | (1 << 9));
    assert_eq!(shown.values[9], "18%*");
    assert_eq!((shown.levels >> 8) & 3, 1);
    assert!(shown.tooltip.contains("Antigravity 整周剩余 18%*"));
    assert_eq!(
        prefs.quota_periods().antigravity,
        MenuBarQuotaPeriod::FiveHour
    );
    prefs.menu_bar_summary = false;
    assert_eq!(menu_content(&summary, &prefs, &system).mask, 0);
}

#[test]
fn network_lengths_roundtrip_and_isolate_invalid_fields() {
    use quotanest_desktop::preferences::{load_preferences, validate_menu_bar_network_length};
    let (original, error) = load_preferences(Ok(
        br#"{"menuBarSummary":true,"timeZone":"Asia/Taipei"}"#.to_vec(),
    ));
    assert_eq!(error, None);
    assert_eq!(original.menu_bar_network_lengths.upload, 3);
    assert_eq!(original.menu_bar_network_lengths.download, 3);
    for upload in 3..=8 {
        assert!(validate_menu_bar_network_length(upload).is_ok());
        for download in 3..=8 {
            let mut prefs = original.clone();
            prefs.menu_bar_network_lengths.upload = upload;
            prefs.menu_bar_network_lengths.download = download;
            let (restored, error) = load_preferences(Ok(serde_json::to_vec(&prefs).unwrap()));
            assert_eq!(error, None);
            assert_eq!(restored, prefs);
        }
    }
    for invalid in [
        serde_json::json!(0),
        serde_json::json!(9),
        serde_json::json!(255),
        serde_json::json!(-1),
        serde_json::json!(3.5),
        serde_json::json!("5"),
        serde_json::json!(null),
    ] {
        let mut value = serde_json::to_value(&original).unwrap();
        value["menuBarNetworkLengths"] = serde_json::json!({"upload":invalid, "download":7});
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
        assert!(error.is_some());
        assert_eq!(restored.menu_bar_network_lengths.upload, 3);
        assert_eq!(restored.menu_bar_network_lengths.download, 7);
        assert_eq!(restored.time_zone, original.time_zone);
        assert!(restored.menu_bar_summary);
    }
    for invalid in [0, 2, 9, 255] {
        assert!(validate_menu_bar_network_length(invalid).is_err());
    }
}

#[test]
fn independent_network_lengths_reach_text_and_native_contract() {
    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let summary = compact_summary(
        None,
        &SummaryContext {
            now,
            today_start: now,
            thresholds: &[],
            default_window_ids: &[],
        },
    );
    let mut prefs = DesktopPreferences::default();
    prefs.menu_bar_network_lengths.download = 5;
    let content = menu_content(
        &summary,
        &prefs,
        &SystemSnapshot {
            upload: Some(12.34 * 1024.0),
            download: Some(12.34 * 1024.0),
            ..Default::default()
        },
    );
    assert_eq!(content.values[7], "12 KB/s");
    assert_eq!(content.values[8], "12.34 KB/s");
    assert_eq!(
        serde_json::to_value(&content).unwrap()["networkLengths"],
        serde_json::json!([3, 5])
    );
}

#[test]
fn system_flags_default_off_and_survive_reload_independently() {
    let (original, error) = quotanest_desktop::preferences::load_preferences(Ok(
        br#"{"menuBarSummary":true,"menuBarItems":{"codex":false},"menuBarSystemItems":{"ram":true}}"#.to_vec(),
    ));
    assert_eq!(error, None);
    assert_eq!(original.menu_bar_system_items.mask(), 1 << 6);
    for mask in 0..64 {
        let mut prefs = original.clone();
        prefs.menu_bar_system_items = SystemMonitorItems {
            cpu: mask & 1 != 0,
            gpu: mask & 2 != 0,
            ram: mask & 4 != 0,
            upload: mask & 8 != 0,
            download: mask & 16 != 0,
            disk: mask & 32 != 0,
        };
        let (restored, error) = quotanest_desktop::preferences::load_preferences(Ok(
            serde_json::to_vec(&prefs).unwrap(),
        ));
        assert_eq!(error, None);
        assert_eq!(restored, prefs);
        let native_mask = (mask & 31) << 4 | (mask & 32) << 5;
        assert_eq!(restored.menu_bar_system_items.mask(), native_mask);
        assert_eq!(restored.menu_bar_items, original.menu_bar_items);
        assert_eq!(restored.popover_items, original.popover_items);
    }
}

#[test]
fn old_system_menu_updates_preserve_the_disk_switch() {
    use quotanest_desktop::preferences::SystemMonitorItemsUpdate;

    let existing = SystemMonitorItems {
        disk: true,
        ..Default::default()
    };
    let legacy: SystemMonitorItemsUpdate = serde_json::from_str(r#"{"cpu":true}"#).unwrap();
    let restored = legacy.apply(existing);
    assert!(restored.cpu && restored.disk);

    let current: SystemMonitorItemsUpdate =
        serde_json::from_str(r#"{"cpu":true,"disk":false}"#).unwrap();
    assert!(!current.apply(restored).disk);
}

#[test]
fn systems_can_display_without_any_vendor_or_known_reading() {
    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let summary = compact_summary(
        None,
        &SummaryContext {
            now,
            today_start: now,
            thresholds: &[],
            default_window_ids: &[],
        },
    );
    let mut prefs = DesktopPreferences {
        menu_bar_summary: true,
        menu_bar_items: serde_json::from_str(
            r#"{"codex":false,"claude":false,"todayTokens":false}"#,
        )
        .unwrap(),
        menu_bar_system_items: SystemMonitorItems {
            cpu: true,
            disk: true,
            download: true,
            ..Default::default()
        },
        ..Default::default()
    };
    let content = menu_content(&summary, &prefs, &SystemSnapshot::default());
    assert_eq!(content.spacing, 12);
    prefs.menu_bar_item_spacing = 24;
    assert_eq!(
        menu_content(&summary, &prefs, &SystemSnapshot::default()).spacing,
        24
    );
    assert_eq!(content.mask, 16 | 256 | 1024);
    assert_eq!(content.values[4], "—");
    assert_eq!(content.values[8], "—");
    assert!(content.tooltip.contains("CPU —"));
    assert_eq!(content.values[10], "—");
    let measured = menu_content(
        &summary,
        &prefs,
        &SystemSnapshot {
            disk: Some(62.4),
            ..Default::default()
        },
    );
    assert_eq!(measured.values[10], "62%");
    assert!(measured.tooltip.contains("硬盘 62%"));
    assert!(!content.tooltip.contains("Codex"));
    prefs.menu_bar_summary = false;
    assert_eq!(
        menu_content(&summary, &prefs, &SystemSnapshot::default()).mask,
        0
    );
}

#[test]
fn spacing_defaults_and_bounds_preserve_other_preferences() {
    use quotanest_desktop::preferences::{load_preferences, validate_menu_bar_item_spacing};
    let (original, error) = load_preferences(Ok(
        br#"{"menuBarSummary":true,"timeZone":"Asia/Taipei"}"#.to_vec(),
    ));
    assert_eq!(error, None);
    assert_eq!(original.menu_bar_item_spacing, 12);
    for spacing in 0..=24 {
        assert!(validate_menu_bar_item_spacing(spacing).is_ok());
        let mut preferences = original.clone();
        preferences.menu_bar_item_spacing = spacing;
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&preferences).unwrap()));
        assert_eq!(error, None);
        assert_eq!(restored, preferences);
    }
    for spacing in [25, 255] {
        assert!(validate_menu_bar_item_spacing(spacing).is_err());
        let mut invalid = original.clone();
        invalid.menu_bar_item_spacing = spacing;
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&invalid).unwrap()));
        assert!(error.unwrap().contains("项目间距"));
        assert_eq!(restored, original);
    }
}

#[test]
fn left_centered_and_full_taskbar_layouts_respect_buttons() {
    assert_eq!(
        taskbar_gap((0, 1920), &[(0, 550), (1750, 1920)], 264, 8),
        Some(1478)
    );
    assert_eq!(
        taskbar_gap((0, 1920), &[(0, 200), (780, 1200), (1750, 1920)], 264, 8),
        Some(1478)
    );
    assert_eq!(
        taskbar_gap((0, 1920), &[(0, 1700), (1650, 1920)], 264, 8),
        None
    );
    assert_eq!(
        taskbar_gap(
            (-1920, 0),
            &[(-1920, -1700), (-1200, -800), (-200, 0)],
            264,
            8
        ),
        Some(-472)
    );
    assert_eq!(taskbar_gap((0, 1000), &[], 264, 8), None);
}

#[test]
fn quota_off_masks_all_vendor_columns_and_preserves_today_tokens() {
    use quotanest_core::domain::compact_summary::{
        CompactAgent, CompactSummary, CompactWindow, QuotaLevel,
    };
    let stale = CompactWindow {
        remaining_pct: 17.0,
        remaining_pct_int: 17,
        level: QuotaLevel::Low,
        observed_at: 1,
        reset_at: None,
        stale: true,
    };
    let agent = CompactAgent {
        short: Some(stale.clone()),
        weekly: Some(stale.clone()),
        fable_weekly: Some(stale),
        today_tokens: Some(424),
    };
    let report = CompactSummary {
        codex: agent.clone(),
        claude: agent.clone(),
        antigravity: Some(agent),
        other_today_tokens: Some(28),
        stale_after_seconds: 60,
    };
    let mut prefs = DesktopPreferences {
        menu_bar_summary: true,
        ..Default::default()
    };
    prefs.menu_bar_items.claude_fable = true;
    prefs.menu_bar_items.antigravity = true;
    let system = SystemSnapshot::default();
    let on = menu_content(&report, &prefs, &system);
    assert_eq!(on.mask, 527);
    assert_ne!(on.levels, 0);

    prefs.quota_fetch_enabled = false;
    let off = menu_content(&report, &prefs, &system);
    assert_eq!(off.mask, 4);
    for index in [0, 1, 3, 9] {
        assert_eq!(off.values[index], "—");
    }
    assert_eq!(off.levels, 0);
    assert_eq!(off.values[2], "1.3K");
    assert!(off.tooltip.contains("已关闭获取套餐余额"));
    assert!(!off.tooltip.contains("17%"));
    if let Some(path) = std::env::var_os("QUOTANEST_QA_MENU_JSON") {
        std::fs::write(path, serde_json::to_vec(&off).unwrap()).unwrap();
    }
    prefs.menu_bar_items.today_tokens = false;
    let fallback = menu_content(&report, &prefs, &system);
    assert_eq!(fallback.mask, 0);
    assert!(fallback.tooltip.contains("已关闭获取套餐余额"));
    prefs.menu_bar_items.today_tokens = true;
    prefs.quota_fetch_enabled = true;
    assert_eq!(menu_content(&report, &prefs, &system).mask, on.mask);
}
