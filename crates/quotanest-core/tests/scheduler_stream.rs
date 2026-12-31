//! 按文件提交的生命周期回归：完整首轮预热、抑制与中途停机的游标边界。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::application::{AgentRegistry, Scheduler, SchedulerConfig};
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, AgentAdapter, OffsetLookup, Platform,
    PortError, PortResult, QuotaCapability, ReadOffset, Store,
};
use quotanest_core::testing::fixtures::{t0, turn_evidence};
use quotanest_core::testing::{FakePlatform, MemoryStore, RecordingOutlet, TokioClock};
use tokio::sync::Notify;

struct StreamingActivity {
    calls: AtomicUsize,
    fail_first: AtomicBool,
    entered: Notify,
    release: Notify,
    offsets: Mutex<Vec<(usize, String, Option<ReadOffset>)>>,
}

#[async_trait]
impl ActivityCapability for StreamingActivity {
    fn watched_directories(&self) -> &[String] {
        &[]
    }

    async fn collect(&self, _: DateTime<Utc>, _: OffsetLookup<'_>) -> PortResult<ActivityBatch> {
        panic!("调度器必须使用流式接口，不能攒完整轮次");
    }

    async fn collect_stream(
        &self,
        _: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        for index in 1..=2 {
            let path = format!("/logs/{index}.jsonl");
            self.offsets
                .lock()
                .unwrap()
                .push((call, path.clone(), offset_of(&path)));
            let batch = ActivityBatch {
                evidence: turn_evidence(&format!("s{index}"), &format!("t{index}"), t0(), true),
                offsets: BTreeMap::from([(
                    path,
                    ReadOffset::with_stat(100 + call as u64, 100 + call as u64, t0()),
                )]),
                ..ActivityBatch::default()
            };
            if !emit(batch) {
                return Ok(());
            }
            if call == 0 && index == 1 {
                // 第一文件已经提交，暂停在第二文件之前，让测试观察或更改运行世代。
                self.entered.notify_one();
                self.release.notified().await;
                if self.fail_first.load(Ordering::SeqCst) {
                    return Err(PortError::new("InterruptedRead"));
                }
            }
        }
        Ok(())
    }
}

struct Adapter {
    info: AgentInfo,
    activity: Arc<StreamingActivity>,
}

#[async_trait]
impl AgentAdapter for Adapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }
    async fn detect(&self, _: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        Ok(Some(Installation::default()))
    }
    fn quota(&self, _: &Installation, _: &Arc<dyn Platform>) -> Option<Arc<dyn QuotaCapability>> {
        None
    }
    fn activity(
        &self,
        _: &Installation,
        _: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        Some(self.activity.clone())
    }
}

struct Harness {
    scheduler: Arc<Scheduler>,
    activity: Arc<StreamingActivity>,
    store: Arc<MemoryStore>,
    outlet: Arc<RecordingOutlet>,
}

fn harness() -> Harness {
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let activity = Arc::new(StreamingActivity {
        calls: AtomicUsize::new(0),
        fail_first: AtomicBool::new(false),
        entered: Notify::new(),
        release: Notify::new(),
        offsets: Mutex::new(Vec::new()),
    });
    let adapter: Arc<dyn AgentAdapter> = Arc::new(Adapter {
        info: AgentInfo::new("codex", "Codex"),
        activity: activity.clone(),
    });
    let registry = Arc::new(AgentRegistry::new(
        vec![adapter],
        platform.clone(),
        BTreeSet::new(),
    ));
    let store = Arc::new(MemoryStore::new());
    let outlet = Arc::new(RecordingOutlet::new("test"));
    let scheduler = Arc::new(Scheduler::new(SchedulerConfig::new(
        registry,
        platform,
        store.clone(),
        Arc::new(TokioClock::new(t0())),
        vec![outlet.clone()],
        "test-secret",
    )));
    Harness {
        scheduler,
        activity,
        store,
        outlet,
    }
}

fn start(scheduler: &Arc<Scheduler>) -> tokio::task::JoinHandle<()> {
    let scheduler = scheduler.clone();
    tokio::spawn(async move { scheduler.start().await })
}

#[tokio::test(start_paused = true)]
async fn initial_stream_commits_each_file_but_suppresses_all_initial_turns() {
    let h = harness();
    for index in 1..=2 {
        h.store.save_offset(
            &format!("/logs/{index}.jsonl"),
            ReadOffset::with_stat(999, 999, t0()),
        );
    }
    let starting = start(&h.scheduler);
    h.activity.entered.notified().await;
    assert_eq!(
        h.store.offset("/logs/1.jsonl").unwrap().bytes,
        100,
        "首文件不等待整轮提交"
    );
    assert_eq!(h.store.offset("/logs/2.jsonl").unwrap().bytes, 999);
    assert!(h.outlet.emitted().is_empty());
    h.activity.release.notify_one();
    starting.await.unwrap();
    assert_eq!(h.store.offset("/logs/2.jsonl").unwrap().bytes, 100);
    assert!(
        h.outlet.emitted().is_empty(),
        "第二文件的旧回合仍在首轮抑制范围内"
    );
    let first: Vec<_> = h
        .activity
        .offsets
        .lock()
        .unwrap()
        .iter()
        .filter(|(call, _, _)| *call == 0)
        .map(|(_, _, offset)| offset.as_ref().unwrap().bytes)
        .collect();
    assert_eq!(first, vec![0, 0], "首轮清零覆盖整个遍历");
    h.scheduler.refresh().await;
    let second: Vec<_> = h
        .activity
        .offsets
        .lock()
        .unwrap()
        .iter()
        .filter(|(call, _, _)| *call == 1)
        .map(|(_, _, offset)| offset.as_ref().unwrap().bytes)
        .collect();
    assert_eq!(second, vec![100, 100], "后续遍历按已提交游标续读");
    assert!(
        h.outlet.emitted().is_empty(),
        "初轮末尾的回合也已记为宣布，不能下轮补发"
    );
    h.scheduler.stop().await;
}

#[tokio::test(start_paused = true)]
async fn stopping_between_files_keeps_first_cursor_and_rejects_the_rest() {
    let h = harness();
    let starting = start(&h.scheduler);
    h.activity.entered.notified().await;
    h.scheduler.stop().await;
    h.activity.release.notify_one();
    starting.await.unwrap();
    assert_eq!(h.store.offset("/logs/1.jsonl").unwrap().bytes, 100);
    assert!(h.store.offset("/logs/2.jsonl").is_none());
    assert!(h.outlet.emitted().is_empty());
}

#[tokio::test(start_paused = true)]
async fn stale_stream_cannot_overwrite_cursors_after_stop_and_restart() {
    let h = harness();
    let old = start(&h.scheduler);
    h.activity.entered.notified().await;
    h.scheduler.stop().await;
    h.scheduler.start().await;
    assert_eq!(h.store.offset("/logs/2.jsonl").unwrap().bytes, 101);
    h.activity.release.notify_one();
    old.await.unwrap();
    assert_eq!(
        h.store.offset("/logs/2.jsonl").unwrap().bytes,
        101,
        "旧世代的100不得覆盖新世代101"
    );
    assert!(h.outlet.emitted().is_empty());
    h.scheduler.stop().await;
}

#[tokio::test(start_paused = true)]
async fn failed_initial_stream_keeps_warmup_and_suppression_for_the_retry() {
    let h = harness();
    h.activity.fail_first.store(true, Ordering::SeqCst);
    let starting = start(&h.scheduler);
    h.activity.entered.notified().await;
    h.activity.release.notify_one();
    starting.await.unwrap();
    assert!(h.store.offset("/logs/2.jsonl").is_none());
    h.scheduler.refresh().await;
    assert_eq!(h.store.offset("/logs/2.jsonl").unwrap().bytes, 101);
    {
        let offsets = h.activity.offsets.lock().unwrap();
        let retried = offsets
            .iter()
            .find(|(call, path, _)| *call == 1 && path == "/logs/1.jsonl")
            .unwrap();
        assert_eq!(
            retried.2.as_ref().unwrap().bytes,
            0,
            "失败后的重试仍是首轮预热"
        );
    }
    assert!(
        h.outlet.emitted().is_empty(),
        "中途失败不能把余下旧回合当新完成通知"
    );
    h.scheduler.stop().await;
}
