use quotanest_core::domain::system_monitor::top_memory_programs;

#[test]
fn aggregates_before_taking_five_and_keeps_distinct_application_identities() {
    let samples = [
        ("a", "App A", 60),
        ("a", "App A", 60),
        ("b", "Same name", 100),
        ("c", "Same name", 90),
        ("d", "App D", 80),
        ("e", "App E", 70),
        ("f", "App F", 65),
    ];
    let result =
        top_memory_programs(samples.map(|(id, name, bytes)| (id.into(), name.into(), bytes)));
    assert_eq!(result.len(), 5);
    assert_eq!(result[0].name, "App A");
    assert_eq!(
        result.iter().map(|p| p.bytes).collect::<Vec<_>>(),
        [120, 100, 90, 80, 70]
    );
    assert_eq!(result.iter().filter(|p| p.name == "Same name").count(), 2);
}

#[test]
fn ties_are_stable_empty_is_empty_and_addition_saturates() {
    assert!(top_memory_programs([]).is_empty());
    let result = top_memory_programs([
        ("b".into(), "Beta".into(), 1),
        ("a".into(), "Alpha".into(), 1),
        ("c".into(), "Large".into(), u64::MAX),
        ("c".into(), "Large".into(), 1),
    ]);
    assert_eq!(
        result.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Large", "Alpha", "Beta"]
    );
    assert_eq!(result[0].bytes, u64::MAX);
}
