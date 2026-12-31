use quotanest_desktop::about::reference_repository_url;

#[test]
fn fixed_project_ids_resolve_to_the_same_repositories_shown_in_about() {
    for (id, url) in [
        (
            "agent-hud-open",
            "https://github.com/jazzenchen/agent-hud-open",
        ),
        ("cc-switch", "https://github.com/farion1231/cc-switch"),
        ("stats", "https://github.com/exelban/stats"),
        (
            "traffic-monitor",
            "https://github.com/zhongyang219/TrafficMonitor",
        ),
    ] {
        assert_eq!(reference_repository_url(id).unwrap(), url);
    }
}

#[test]
fn arbitrary_urls_commands_and_unknown_ids_are_rejected() {
    for id in [
        "",
        "unknown",
        "https://example.com",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "stats;open other",
    ] {
        assert!(reference_repository_url(id).is_err());
    }
}
