use chrono::{DateTime, Utc};
use quotanest_desktop::{preferences::load_preferences, time_zone};

#[test]
fn day_boundaries_match_frontend_fixture() {
    let rows: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../protocol/fixtures/time-zones.json"
    ))
    .unwrap();
    for row in rows.as_array().unwrap() {
        let parse = |key: &str| row[key].as_str().unwrap().parse::<DateTime<Utc>>().unwrap();
        let zone = row["zone"].as_str().unwrap();
        assert_eq!(
            time_zone::day_start(parse("now"), Some(zone)),
            parse("start"),
            "{zone}"
        );
        assert_eq!(
            time_zone::day_start(parse("end"), Some(zone)),
            parse("end"),
            "{zone}"
        );
    }
}

#[test]
fn validates_settings_and_recovers_only_bad_time_zone() {
    for zone in [
        None,
        Some("UTC"),
        Some("Asia/Shanghai"),
        Some("America/New_York"),
        Some("Asia/Kathmandu"),
    ] {
        assert!(time_zone::validate(zone).is_ok());
    }
    for zone in ["", "Mars/Olympus", "../../etc/passwd"] {
        assert!(time_zone::validate(Some(zone)).is_err());
    }
    let (value, error) = load_preferences(Ok(
        br#"{"menuBarSummary":true,"menuBarItems":{"claude":false},"timeZone":"invalid"}"#.to_vec(),
    ));
    assert!(value.time_zone.is_none());
    assert!(value.menu_bar_summary);
    assert!(!value.menu_bar_items.claude);
    assert!(error.unwrap().contains("时区"));
    let (old, error) = load_preferences(Ok(b"{}".to_vec()));
    assert!(old.time_zone.is_none());
    assert!(error.is_none());
    let (value, error) = load_preferences(Ok(br#"{"timeZone":"America/New_York"}"#.to_vec()));
    assert_eq!(value.time_zone.as_deref(), Some("America/New_York"));
    assert!(error.is_none());
}
