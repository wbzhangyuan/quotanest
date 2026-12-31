//! 菜单栏那一格的两条规则：今日 Token 只加勾选的厂商；K/M/B 缩写与前端同表。

use quotanest_core::domain::compact_summary::{CompactAgent, CompactSummary, STALE_AFTER_SECONDS};
use quotanest_desktop::presentations::{compact_tokens, menu_today_tokens};
use quotanest_desktop::types::MenuBarItems;

fn summary(codex: Option<u64>, claude: Option<u64>) -> CompactSummary {
    summary_with_other(codex, claude, None)
}

fn summary_with_other(
    codex: Option<u64>,
    claude: Option<u64>,
    other: Option<u64>,
) -> CompactSummary {
    summary_full(codex, claude, None, other)
}

fn summary_full(
    codex: Option<u64>,
    claude: Option<u64>,
    antigravity: Option<u64>,
    other: Option<u64>,
) -> CompactSummary {
    CompactSummary {
        codex: CompactAgent {
            today_tokens: codex,
            ..CompactAgent::default()
        },
        claude: CompactAgent {
            today_tokens: claude,
            ..CompactAgent::default()
        },
        antigravity: antigravity.map(|today_tokens| CompactAgent {
            today_tokens: Some(today_tokens),
            ..CompactAgent::default()
        }),
        other_today_tokens: other,
        stale_after_seconds: STALE_AFTER_SECONDS,
    }
}

fn items(codex: bool, claude: bool) -> MenuBarItems {
    MenuBarItems {
        codex,
        claude,
        today_tokens: true,
        claude_fable: false,
        antigravity: false,
    }
}

#[test]
fn hidden_vendor_is_left_out_of_the_menu_bar_total() {
    let both = summary(Some(100), Some(23));
    assert_eq!(menu_today_tokens(&both, &items(true, true)), Some(123));
    assert_eq!(menu_today_tokens(&both, &items(true, false)), Some(100));
    assert_eq!(menu_today_tokens(&both, &items(false, true)), Some(23));
    // 两家都隐藏时没有可显示的数；这一格本来也不会画出来。
    assert_eq!(menu_today_tokens(&both, &items(false, false)), None);
    // 单独开启 Fable 也不改变厂商范围，更不能把 Claude Token 加两次。
    for (codex, claude) in [(false, false), (true, false), (false, true), (true, true)] {
        let original = items(codex, claude);
        let fable = MenuBarItems {
            claude_fable: true,
            ..original.clone()
        };
        assert_eq!(
            menu_today_tokens(&both, &original),
            menu_today_tokens(&both, &fable)
        );
    }
}

#[test]
fn no_report_is_dash_not_zero_and_saturates() {
    assert_eq!(
        menu_today_tokens(&summary(None, None), &items(true, true)),
        None
    );
    assert_eq!(
        menu_today_tokens(&summary(None, Some(0)), &items(true, true)),
        Some(0)
    );
    assert_eq!(
        menu_today_tokens(&summary(Some(u64::MAX), Some(1)), &items(true, true)),
        Some(u64::MAX)
    );
    assert_eq!(compact_tokens(None), "—");
}

#[test]
fn other_activity_vendors_are_included_when_today_tokens_is_enabled() {
    let with_agy = summary_full(Some(100), Some(23), Some(50), Some(7));
    assert_eq!(menu_today_tokens(&with_agy, &items(true, true)), Some(130));
    assert_eq!(menu_today_tokens(&with_agy, &items(true, false)), Some(107));
    assert_eq!(menu_today_tokens(&with_agy, &items(false, false)), Some(7));
    let agy_only = MenuBarItems {
        antigravity: true,
        ..items(false, false)
    };
    assert_eq!(menu_today_tokens(&with_agy, &agy_only), Some(57));
    let mut hidden_tokens = items(true, true);
    hidden_tokens.today_tokens = false;
    assert_eq!(menu_today_tokens(&with_agy, &hidden_tokens), Some(123));
}

#[test]
fn compact_tokens_matches_the_shared_fixture() {
    let table: Vec<(u64, String)> = serde_json::from_str(include_str!(
        "../../../../protocol/fixtures/compact-tokens.json"
    ))
    .expect("夹具是 [value, label] 的数组");
    assert!(table.len() >= 10);
    for (value, label) in table {
        assert_eq!(compact_tokens(Some(value)), label, "{value}");
    }
}
