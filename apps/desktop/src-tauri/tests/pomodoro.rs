use quotanest_desktop::pomodoro::{
    PomodoroAction as Action, PomodoroPhase as Phase, Timer, persist,
};

#[test]
fn pause_resume_excludes_paused_time_and_completes_once() {
    let mut timer = Timer::load(None).unwrap();
    timer.apply(Action::Start, 1_000);
    timer.apply(Action::Start, 2_000); // 重复开始不得改截止时间。
    timer.apply(Action::Pause, 61_000);
    assert_eq!(timer.remaining_ms, 24 * 60_000);
    timer.apply(Action::Start, 361_000);
    timer.tick(361_000 + 24 * 60_000 + 9_000);
    timer.tick(4_000_000);
    assert!(timer.completed);
    assert_eq!(
        timer
            .archive
            .records
            .iter()
            .map(|r| r.ended_at - r.started_at)
            .sum::<i64>(),
        25 * 60_000
    );
    assert_eq!(
        timer.archive.records.iter().filter(|r| r.completed).count(),
        1
    );
    assert_eq!(timer.archive.records.len(), 2);
}

#[test]
fn resets_and_phase_changes_preserve_actual_partial_time() {
    let mut timer = Timer::load(None).unwrap();
    timer.apply(Action::Start, 10_000);
    timer.apply(Action::Break, 40_000);
    assert_eq!(timer.phase, Phase::Break);
    timer.apply(Action::Start, 50_000);
    timer.apply(Action::Reset, 70_000);
    assert_eq!(timer.remaining_ms, 5 * 60_000);
    assert_eq!(timer.archive.records.len(), 2);
    assert_eq!(
        timer.archive.records[0].ended_at - timer.archive.records[0].started_at,
        30_000
    );
    assert_eq!(
        timer.archive.records[1].ended_at - timer.archive.records[1].started_at,
        20_000
    );
    assert!(timer.archive.records.iter().all(|r| !r.completed));
}

#[test]
fn restart_keeps_checkpoint_and_never_counts_offline_time() {
    let mut timer = Timer::load(None).unwrap();
    timer.apply(Action::Start, 1_000);
    timer.tick(32_000);
    let bytes = serde_json::to_vec(&timer.archive).unwrap();
    let restarted = Timer::load(Some(&bytes)).unwrap();
    assert!(restarted.archive.active.is_none());
    assert_eq!(restarted.remaining_ms, 25 * 60_000);
    assert_eq!(restarted.archive.records[0].ended_at, 32_000);
    assert!(!restarted.archive.records[0].completed);
}

#[test]
fn corrupt_and_invalid_archives_are_rejected() {
    assert!(Timer::load(Some(b"not json")).is_err());
    let invalid = br#"{"records":[{"phase":"focus","startedAt":10,"endedAt":1600011,"completed":false}],"active":null}"#;
    assert!(Timer::load(Some(invalid)).is_err());
    let invalid = br#"{"records":[],"active":{"phase":"break","startedAt":100,"deadline":300100,"observedAt":300101}}"#;
    assert!(Timer::load(Some(invalid)).is_err());
}

#[test]
fn atomic_history_save_survives_reload_and_write_failure_keeps_original() {
    let root = std::env::temp_dir().join(format!("zyglance-pomodoro-{}", std::process::id()));
    let path = root.join("history.json");
    let mut timer = Timer::load(None).unwrap();
    timer.apply(Action::Start, 1_000);
    timer.apply(Action::Pause, 21_000);
    persist(&path, &timer.archive).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        Timer::load(Some(&bytes)).unwrap().archive.records,
        timer.archive.records
    );
    // 临时文件位置被目录占据，使本次原子写失败。
    std::fs::create_dir(path.with_extension("json.tmp")).unwrap();
    assert!(persist(&path, &timer.archive).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    std::fs::remove_dir_all(root).unwrap();
}
