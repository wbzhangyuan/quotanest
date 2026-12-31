use quotanest_desktop::platform::validate_calendar_range;
use quotanest_desktop::preferences::{load_preferences, validate_calendar_preferences};
use quotanest_desktop::types::{CalendarPreferences, CalendarWorkSchedule};

#[test]
fn calendar_preferences_preserve_legacy_settings_and_round_trip() {
    let (mut value, error) = load_preferences(Ok(br#"{"menuBarItemSpacing":18}"#.to_vec()));
    assert!(error.is_none());
    assert_eq!(value.calendar, CalendarPreferences::default());
    value.calendar = CalendarPreferences {
        week_start: 0,
        highlighted_weekdays: vec![1, 3, 6],
        show_lunar: true,
        show_festivals: true,
        show_workdays: true,
        show_official_holidays: true,
        work_schedule: CalendarWorkSchedule::Alternating,
        custom_rest_weekdays: vec![1, 2, 3],
        big_week_start: Some("2026-10-08".into()),
    };
    let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
    assert!(error.is_none());
    assert_eq!(restored, value);
}

#[test]
fn invalid_calendar_settings_do_not_erase_unrelated_preferences() {
    for calendar in [
        r#"{"weekStart":7}"#,
        r#"{"highlightedWeekdays":[1,1]}"#,
        r#"{"workSchedule":"alternating"}"#,
        r#"{"bigWeekStart":"2026-02-30"}"#,
        r#"{"showLunar":"yes"}"#,
        r#"{"showOfficialHolidays":"yes"}"#,
        r#"{"workSchedule":"unknown"}"#,
        r#"{"workSchedule":"custom","customRestWeekdays":[7]}"#,
        r#"{"customRestWeekdays":[1,1]}"#,
        r#"{"customRestWeekdays":"monday"}"#,
    ] {
        let (value, error) = load_preferences(Ok(format!(
            r#"{{"calendar":{calendar},"menuBarItemSpacing":18}}"#
        )
        .into_bytes()));
        assert!(error.unwrap().contains("日历"));
        assert_eq!(value.menu_bar_item_spacing, 18);
        assert_eq!(value.calendar, CalendarPreferences::default());
    }
}

#[test]
fn custom_calendar_schedule_preserves_old_choices_and_all_weekly_combinations() {
    let (legacy, error) = load_preferences(Ok(
        br#"{"calendar":{"workSchedule":"alternating","bigWeekStart":"2026-10-08"},"menuBarItemSpacing":18}"#.to_vec(),
    ));
    assert!(error.is_none());
    assert_eq!(
        legacy.calendar.work_schedule,
        CalendarWorkSchedule::Alternating
    );
    assert_eq!(legacy.calendar.custom_rest_weekdays, vec![6, 0]);
    assert!(!legacy.calendar.show_official_holidays);
    for mask in 0..128 {
        let mut value = legacy.clone();
        value.calendar.work_schedule = CalendarWorkSchedule::Custom;
        value.calendar.custom_rest_weekdays = (0..7).filter(|day| mask & (1 << day) != 0).collect();
        assert!(validate_calendar_preferences(&value.calendar).is_ok());
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
        assert!(error.is_none());
        assert_eq!(restored, value);
    }
}

#[test]
fn calendar_settings_validate_weekdays_and_reference_date() {
    let mut options = CalendarPreferences::default();
    for day in 0..7 {
        options.week_start = day;
        options.highlighted_weekdays = vec![day];
        assert!(validate_calendar_preferences(&options).is_ok());
    }
    options.highlighted_weekdays = vec![7];
    assert!(validate_calendar_preferences(&options).is_err());
    options.highlighted_weekdays.clear();
    options.work_schedule = CalendarWorkSchedule::Alternating;
    assert!(validate_calendar_preferences(&options).is_err());
    for day in ["2026-02-29", "1899-12-31", "2100-11-01", "2026-2-01"] {
        options.big_week_start = Some(day.into());
        assert!(validate_calendar_preferences(&options).is_err());
    }
    options.big_week_start = Some("2024-02-29".into());
    assert!(validate_calendar_preferences(&options).is_ok());
}

#[test]
fn calendar_query_is_bounded_before_native_access() {
    let start = 1_790_000_000_000.0;
    assert!(validate_calendar_range(start, start + 44.0 * 86_400_000.0).is_ok());
    assert!(validate_calendar_range(start, start + 46.0 * 86_400_000.0).is_err());
    assert!(validate_calendar_range(start, start).is_err());
    assert!(validate_calendar_range(f64::NAN, start).is_err());
    assert!(validate_calendar_range(start, f64::INFINITY).is_err());
    assert!(validate_calendar_range(-9e15, -9e15 + 1000.0).is_err());
}
