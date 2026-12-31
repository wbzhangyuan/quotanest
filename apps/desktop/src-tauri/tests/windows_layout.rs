//! 不调用 Windows API，只验证后台布局查询的调度边界。
#[path = "../src/windows_layout.rs"]
mod layout;
use layout::{LayoutKey, LayoutWorker};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn key(width: i32) -> LayoutKey {
    LayoutKey {
        taskbar: 1,
        process_id: 2,
        bounds: [0, 0, 1200, 40],
        width,
        margin: 8,
        dpi: 96,
    }
}
fn until(mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "后台线程应及时完成"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn blocked_query_never_blocks_poll_or_creates_another_worker() {
    let (started, seen) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut worker = LayoutWorker::new(move |key| {
        started.send((key, std::thread::current().id())).unwrap();
        wait.recv().unwrap();
        Some(500)
    });
    assert_eq!(worker.poll(key(100)), None);
    let (_, thread) = seen.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_ne!(thread, std::thread::current().id());
    for width in 100..200 {
        assert_eq!(worker.poll(key(width)), None);
    }
    assert!(seen.try_recv().is_err());
    release.send(()).unwrap();
}

#[test]
fn returning_to_same_key_does_not_accept_result_from_old_generation() {
    let (started, seen) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut worker = LayoutWorker::new(move |key| {
        started.send(key).unwrap();
        wait.recv().unwrap();
        Some(500)
    });
    let now = Instant::now();
    worker.poll_at(key(100), now);
    seen.recv_timeout(Duration::from_secs(1)).unwrap();
    worker.poll_at(key(200), now);
    worker.poll_at(key(100), now);
    release.send(()).unwrap();
    // 消费旧身份结果时必须仍隐藏，且只能在旧查询结束后启动新的唯一查询。
    until(|| {
        assert_eq!(worker.poll_at(key(100), now), None);
        seen.try_recv().is_ok()
    });
    release.send(()).unwrap();
    until(|| worker.poll_at(key(100), now) == Some(500));
}

#[test]
fn completed_result_expires_and_new_identity_hides_it_immediately() {
    let mut worker = LayoutWorker::new(|_| Some(500));
    let now = Instant::now();
    until(|| worker.poll_at(key(100), now) == Some(500));
    let later = now + Duration::from_secs(6);
    assert_eq!(worker.poll_at(key(100), later), None);
    assert_eq!(worker.poll_at(key(200), later), None);
}
