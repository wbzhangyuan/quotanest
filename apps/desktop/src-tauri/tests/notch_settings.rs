use quotanest_desktop::{
    notch_settings::{
        application_options, dock_icon_visible, normalize_options, plugin_notch_options,
    },
    preferences::load_preferences,
    types::{DesktopPreferences, NotchPreferences},
};

#[test]
fn normal_windows_keep_dock_icon_independent_of_background_preference() {
    for preference in [None, Some(false), Some(true)] {
        // 打开和最小化的普通窗口均由平台归为 has_window=true。
        assert!(dock_icon_visible(true, preference));
    }
    assert!(!dock_icon_visible(false, None));
    assert!(!dock_icon_visible(false, Some(false)));
    assert!(dock_icon_visible(false, Some(true)));
}

#[test]
fn application_changes_preserve_notch_and_other_application_choices() {
    let current = NotchPreferences {
        always_hide: true,
        double_click_hide: true,
        ..Default::default()
    };
    for key in [
        "windowAlwaysOnTop",
        "showMenuBarIcon",
        "showDockIcon",
        "launchAtLogin",
        "showWindowOnLaunch",
    ] {
        let updated = application_options(current.clone(), key, true).unwrap();
        assert_eq!(serde_json::to_value(&updated).unwrap()[key], true);
        assert!(updated.always_hide && updated.double_click_hide);
        let restored = application_options(updated, key, false).unwrap();
        let mut expected = current.clone();
        match key {
            "windowAlwaysOnTop" => expected.window_always_on_top = false,
            "showMenuBarIcon" => expected.show_menu_bar_icon = false,
            "showDockIcon" => expected.show_dock_icon = Some(false),
            "launchAtLogin" => expected.launch_at_login = false,
            "showWindowOnLaunch" => expected.show_window_on_launch = false,
            _ => unreachable!(),
        }
        assert_eq!(restored, expected);
    }
    assert!(application_options(current.clone(), "alwaysHide", false).is_err());
    assert!(application_options(current, "unknown", true).is_err());
}

#[test]
fn stale_plugin_settings_cannot_overwrite_application_behavior() {
    let current = NotchPreferences {
        window_always_on_top: true,
        show_menu_bar_icon: false,
        show_dock_icon: Some(false),
        launch_at_login: true,
        show_window_on_launch: false,
        ..Default::default()
    };
    let requested = NotchPreferences {
        always_hide: true,
        double_click_hide: true,
        ..Default::default()
    };
    let next = plugin_notch_options(current.clone(), requested.clone(), None).unwrap();
    assert_eq!(
        next,
        NotchPreferences {
            always_hide: true,
            double_click_hide: true,
            ..current.clone()
        }
    );
    assert!(plugin_notch_options(current.clone(), requested.clone(), Some(true)).is_err());
    assert!(plugin_notch_options(current, requested, Some(false)).is_err());
}

#[test]
fn old_preferences_do_not_change_display_or_login_settings() {
    let (preferences, error) = load_preferences(Ok(
        br#"{"timeZone":"Asia/Taipei","menuBarSummary":true}"#.to_vec(),
    ));
    assert!(error.is_none());
    assert_eq!(preferences.notch, NotchPreferences::default());
    assert!(!preferences.notch.always_hide);
    assert!(!preferences.notch.launch_at_login);
    assert_eq!(preferences.notch.show_dock_icon, None);
    assert_eq!(preferences.time_zone.as_deref(), Some("Asia/Taipei"));
    assert!(preferences.menu_bar_summary);
}

#[test]
fn restoration_turns_off_auto_hide_without_changing_other_choices() {
    let options = NotchPreferences {
        always_hide: true,
        double_click_hide: true,
        show_menu_bar_icon: false,
        ..Default::default()
    };
    let restored = normalize_options(options.clone(), Some(false), None);
    assert!(!restored.always_hide);
    assert!(restored.double_click_hide);
    assert!(!restored.show_menu_bar_icon);
    assert_eq!(
        normalize_options(options.clone(), Some(true), None),
        options
    );
    assert!(normalize_options(options, None, Some(true)).launch_at_login);
}

#[test]
fn notch_options_round_trip_without_changing_usage_preferences() {
    let mut preferences = DesktopPreferences {
        menu_bar_item_spacing: 18,
        ..Default::default()
    };
    for mask in 0..128 {
        preferences.notch = NotchPreferences {
            always_hide: mask & 1 != 0,
            double_click_hide: mask & 2 != 0,
            window_always_on_top: mask & 4 != 0,
            show_menu_bar_icon: mask & 8 != 0,
            show_dock_icon: Some(mask & 16 != 0),
            launch_at_login: mask & 32 != 0,
            show_window_on_launch: mask & 64 != 0,
        };
        let bytes = serde_json::to_vec(&preferences).unwrap();
        let (loaded, error) = load_preferences(Ok(bytes));
        assert!(error.is_none());
        assert_eq!(loaded, preferences);
    }
}
