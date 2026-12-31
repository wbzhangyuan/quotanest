use quotanest_desktop::{
    preferences::load_preferences, types::WidgetPreferences, widget_settings::parse_widget_url,
};

#[test]
fn widget_links_only_accept_known_kinds() {
    for kind in ["quota", "tokens", "overview", "details"] {
        assert_eq!(
            parse_widget_url(&format!("quotanest://widget/{kind}")),
            Some(kind)
        );
    }
    for value in [
        "https://widget/quota",
        "quotanest://widget/quota?file=/tmp",
        "quotanest://widget/../quota",
        "quotanest://widget/unknown",
    ] {
        assert_eq!(parse_widget_url(value), None);
    }
}

#[test]
fn widget_preferences_round_trip_without_changing_old_defaults() {
    let (mut preferences, error) = load_preferences(Ok(b"{}".to_vec()));
    assert!(error.is_none());
    assert!(preferences.widgets.is_empty());
    preferences.widgets.insert(
        "quota".into(),
        WidgetPreferences {
            vendor: "claude".into(),
            account_key: Some("selected".into()),
            quota_model: Some("fable".into()),
            token_model: None,
        },
    );
    let (restored, error) = load_preferences(Ok(serde_json::to_vec(&preferences).unwrap()));
    assert!(error.is_none());
    assert_eq!(restored, preferences);
}
