use quotanest_desktop::app_menu::{SETTINGS_PAGES, settings_page};

#[test]
fn settings_menu_only_routes_known_pages() {
    for (page, _) in SETTINGS_PAGES {
        assert_eq!(settings_page(&format!("settings:{page}")), Some(page));
    }
    for invalid in [
        "general",
        "settings:",
        "settings:time",
        "settings:../about",
        "settings:ABOUT",
        "app:quit",
    ] {
        assert_eq!(settings_page(invalid), None);
    }
}
