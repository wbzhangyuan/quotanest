use quotanest_desktop::preferences::load_preferences;
use quotanest_desktop::types::{MenuBarItems, PopoverItems};

#[test]
fn legacy_selection_is_inherited_once_then_independent_from_menu() {
    let (mut value, error) = load_preferences(Ok(
        br#"{"menuBarItems":{"codex":false,"claude":true,"todayTokens":false}}"#.to_vec(),
    ));
    assert!(error.is_none());
    assert_eq!(
        value.popover_items,
        Some(PopoverItems {
            codex: false,
            claude: true,
            claude_fable: true,
            today_tokens: true,
            ..PopoverItems::default()
        })
    );
    value.menu_bar_items = MenuBarItems {
        codex: true,
        claude: false,
        claude_fable: false,
        antigravity: true,
        today_tokens: false,
    };
    let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
    assert!(error.is_none());
    assert_eq!(restored, value);
}

#[test]
fn legacy_enabled_account_rule_keeps_its_source_available() {
    let (value, error) = load_preferences(Ok(br#"{"menuBarItems":{"claude":false},"displayRules":[{"vendor":"claude","accountKey":null,"menuBar":false,"popover":true,"textWarning":true,"messagePush":false,"warningPercent":20}]}"#.to_vec()));
    assert!(error.is_none());
    let items = value.popover_items.unwrap();
    assert!(items.claude && items.claude_fable);
}

#[test]
fn all_popover_combinations_survive_reload_without_changing_menu_or_periods() {
    for mask in 0..128 {
        let (mut value, _) = load_preferences(Ok(
            br#"{"menuBarQuotaPeriod":"weekly","menuBarItems":{"codex":false,"claude":true}}"#
                .to_vec(),
        ));
        value.popover_items = Some(PopoverItems {
            codex: mask & 1 != 0,
            claude: mask & 2 != 0,
            claude_fable: mask & 4 != 0,
            antigravity: mask & 64 != 0,
            today_tokens: mask & 8 != 0,
            calendar: mask & 16 != 0,
            pomodoro: mask & 32 != 0,
            vendors: Default::default(),
        });
        let (restored, error) = load_preferences(Ok(serde_json::to_vec(&value).unwrap()));
        assert!(error.is_none());
        assert_eq!(restored, value);
    }
}

#[test]
fn old_popover_settings_enable_new_tools_without_losing_selections() {
    let (value, error) = load_preferences(Ok(
        br#"{"popoverItems":{"codex":false,"claude":true,"claudeFable":false,"todayTokens":false}}"#.to_vec(),
    ));
    assert!(error.is_none());
    let items = value.popover_items.unwrap();
    assert!(!items.codex && !items.today_tokens && !items.claude_fable);
    assert!(items.antigravity && items.calendar && items.pomodoro);
}
