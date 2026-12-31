//! 两条线真并发时的回归用例：额度线记已宣布键与活动线裁已宣布键必须互斥。
//!
//! # 为什么不能放进 `tests/scheduler.rs`
//!
//! 那边每条用例都跑在 `#[tokio::test(start_paused = true)]` 的**单线程**运行时上：
//! 虚拟时间只在所有任务都空闲时才推进，两条线永远是「一条跑完另一条才动」，
//! 结构上撞不出并发缺陷。本文件反过来，用 `flavor = "multi_thread"` 的真运行时
//! （与 `quotanest-cli` 的 `#[tokio::main]` 同一种），并且**不靠运气**：
//! 交错点由假 Store 与假额度能力之间的一个闸门钉死，见 [`Trap`]。
//!
//! # 钉的是哪条交错
//!
//! `Scheduler::publish_report` 按**状态里的窗口**算出该保留的已宣布键 `keep`，
//! 再 `Store::prune_announced(&keep)`。键只由「采样 windowId + 阈值 + reset_at」
//! 决定，与剩余百分比无关——所以只要额度线能在「活动线读到窗口」与「活动线裁键」
//! 之间把一把**新名字**的键记进 Store，那把键就会被按旧窗口算出的 `keep` 裁掉，
//! 下一次读数于是把同一条额度告警再报一遍。
//!
//! 「名字变新」有两条真路径，两条各一个用例：
//!
//! 1. [`first_successful_read_survives_a_concurrent_prune`]：状态里一个窗口都还没有
//!    （启动后第一次成功读数）。此时 `publish_report` 走 `keep_all_of` 分支，按它
//!    自己那份**陈旧**的 `announced()` 快照保留，刚记下的键不在里面。
//! 2. [`window_rollover_survives_a_concurrent_prune`]：窗口翻转，`reset_at` 变成
//!    下一个周期，键随之改名。这是 2026-09-20 架构审查 A3 原文描述的那条。
//!
//! 两条都以「同一条 `QuotaLow` 只发一次」收尾——这才是用户看得见的东西。
//!
//! # 自带的时钟与平台
//!
//! 时钟在本文件里现写一个：`quotanest_core::testing` 的时钟假实现正被别的卡挪位置，
//! 本用例不该跟着漂。平台用 `FakePlatform`，但两个 Agent 都没有活动能力，
//! 所以它实际上只被 `detect()` 走个过场。

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::application::{AgentRegistry, Scheduler, SchedulerConfig};
use quotanest_core::domain::{
    AgentInfo, Installation, QuotaError, QuotaReading, QuotaSample, RawWindow, UsageEvent,
};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Outlet, Platform, PortResult, QuotaCapability,
    ReadOffset, Store,
};
use quotanest_core::testing::fixtures::t0;
use quotanest_core::testing::{FakePlatform, HookedStore, RecordingOutlet, StoreHooks};
use quotanest_protocol::messages::{HudEvent, HudEventKind};
use quotanest_protocol::models::{TokenBucket, UsageReport};

/// 归一化账号标识用的密钥。本文件的读数不带账号，它只是必填项。
const TEST_SECRET: &str = "test-secret";

/// 闸门放行之后，活动线最多等额度线多久。
///
/// 缺陷还在时额度线只需几十微秒就能走完「写状态 → 算告警 → 记键」，所以这个值
/// 宽到什么程度都不影响红；修好之后额度线被挡在 `publish` 锁外面，等待必定走满，
/// 于是它同时也是这两条用例在绿路径上的固定开销。取 500 毫秒：比需要的量级大三个
/// 数量级，又不至于让用例变慢到讨厌。
const HANDOFF_TIMEOUT: Duration = Duration::from_millis(500);

/// 额度线等闸门的上限。走到这个上限说明用例本身编排错了，不是被测代码的问题。
const GATE_TIMEOUT: Duration = Duration::from_secs(10);

// ======================================================================= 时钟

/// 跟着运行时走的时钟：`now()` = 基准时刻 + 从构造起的单调增量。
struct TestClock {
    base_utc: DateTime<Utc>,
    base_instant: Instant,
}

impl TestClock {
    fn new(base_utc: DateTime<Utc>) -> Self {
        Self {
            base_utc,
            base_instant: Instant::now(),
        }
    }
}

#[async_trait]
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        let elapsed = self.base_instant.elapsed();
        self.base_utc + TimeDelta::from_std(elapsed).expect("用例跑不了那么久")
    }

    async fn sleep(&self, d: TimeDelta) {
        tokio::time::sleep(d.to_std().unwrap_or(Duration::ZERO)).await;
    }
}

// ======================================================================= 闸门

/// 两条线的会合装置，把「谁先谁后」从调度运气变成写死的顺序。
///
/// 一次完整的编排：
///
/// 1. 用例调 [`Trap::arm`]；
/// 2. 活动线走到 `Store::prune_announced`（此时它手里的 `keep` 与 `announced()`
///    快照都已经取好，正是「陈旧」的那一份），[`Trap::hold_before_prune`] 把它拦住，
///    顺手开闸放额度线走；
/// 3. 额度线的 `QuotaCapability::read()` 一直等在 [`Trap::wait_gate`] 上，这时才返回
///    读数，接着去写状态、算告警、记键；
/// 4. 记键时 [`Trap::note_marked`] 通知活动线，活动线继续往下裁。
///
/// 缺陷还在时第 3、4 步能插进第 2 步中间，那把新键当场被裁掉。修好之后第 3 步的
/// 后半段要先拿 `publish` 锁，而锁正被卡在第 2 步的活动线握着，于是第 4 步永远不来，
/// 活动线等满 [`HANDOFF_TIMEOUT`] 自己往下走——这正是修复要达成的互斥。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// 没在编排，两条线各走各的。
    Idle,
    /// 已布置，等活动线走到 `prune_announced`。
    Armed,
    /// 活动线已被拦在 `prune_announced` 前，闸门已开。
    Engaged,
    /// 额度线记下了新键。
    Marked,
    /// 这次编排用完了，之后一律放行。
    Done,
}

struct Trap {
    phase: Mutex<Phase>,
    changed: Condvar,
    gate: tokio::sync::Notify,
}

impl Trap {
    fn new() -> Self {
        Self {
            phase: Mutex::new(Phase::Idle),
            changed: Condvar::new(),
            gate: tokio::sync::Notify::new(),
        }
    }

    fn arm(&self) {
        *self.phase.lock().expect("闸门锁没被毒化") = Phase::Armed;
    }

    /// 额度线在这里等开闸。闸门是「存票」语义，先开后等也拿得到。
    async fn wait_gate(&self) {
        if tokio::time::timeout(GATE_TIMEOUT, self.gate.notified())
            .await
            .is_err()
        {
            panic!("额度线等闸门超时：用例的编排错了，不是被测代码的问题");
        }
    }

    /// 活动线在 `prune_announced` 之前被拦一次。返回后随便它裁。
    fn hold_before_prune(&self) {
        let mut phase = self.phase.lock().expect("闸门锁没被毒化");
        if *phase != Phase::Armed {
            return;
        }
        *phase = Phase::Engaged;
        drop(phase);

        // 放额度线走，然后等它记完键。
        self.gate.notify_one();

        let deadline = Instant::now() + HANDOFF_TIMEOUT;
        let mut phase = self.phase.lock().expect("闸门锁没被毒化");
        while *phase == Phase::Engaged {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            phase = self
                .changed
                .wait_timeout(phase, remaining)
                .expect("闸门锁没被毒化")
                .0;
        }
        *phase = Phase::Done;
    }

    /// 额度线每记一把键就报一声；只有正卡着活动线的那一次算数。
    fn note_marked(&self) {
        let mut phase = self.phase.lock().expect("闸门锁没被毒化");
        if *phase == Phase::Engaged {
            *phase = Phase::Marked;
            self.changed.notify_all();
        }
    }
}

// ======================================================================= Store

/// 语义全部委托给 [`MemoryStore`]，只在 `mark_announced` 与 `prune_announced`
/// 两处挂上 [`Trap`]。
struct TrapStore {
    inner: HookedStore,
}

impl TrapStore {
    fn new(trap: Arc<Trap>) -> Self {
        let trap_before_prune = trap.clone();
        let hooks = StoreHooks {
            before_prune_announced: Some(Box::new(move |_keep: &BTreeSet<String>| {
                // 拦在裁之前：调用方的 `keep` 与它读到的 `announced()` 快照都已经取好，
                // 这一刻的暂停等价于「线程在这两步之间被抢占」。
                //
                // 必须走 `block_in_place`，不能直接在 worker 线程上阻塞：被唤醒的任务会被
                // tokio 放进**当前 worker 的 LIFO 槽**，那个槽不参与工作窃取，而当前 worker
                // 正是被拦住的这条线——额度线于是一直睡到本次等待超时，交错根本发生不了。
                // `block_in_place` 让运行时把这条 worker 的队列交给另一条线程接管。
                tokio::task::block_in_place(|| trap_before_prune.hold_before_prune());
            })),
            after_mark_announced: Some(Box::new(move |_key: &str| trap.note_marked())),
            ..Default::default()
        };
        Self {
            inner: HookedStore::new(hooks),
        }
    }
}

impl Store for TrapStore {
    fn offset(&self, path: &str) -> Option<ReadOffset> {
        self.inner.offset(path)
    }

    fn save_offset(&self, path: &str, offset: ReadOffset) {
        self.inner.save_offset(path, offset);
    }

    fn append_quota_samples(&self, samples: &[QuotaSample]) {
        self.inner.append_quota_samples(samples);
    }

    fn samples(&self, window_id: &str, since: DateTime<Utc>) -> Vec<QuotaSample> {
        self.inner.samples(window_id, since)
    }

    fn announced(&self) -> BTreeSet<String> {
        self.inner.announced()
    }

    fn mark_announced(&self, key: &str) {
        self.inner.mark_announced(key);
    }

    fn prune_announced(&self, keep: &BTreeSet<String>) {
        self.inner.prune_announced(keep);
    }

    fn retained_report(&self) -> Option<UsageReport> {
        self.inner.retained_report()
    }

    fn retain(&self, report: &UsageReport) {
        self.inner.retain(report);
    }

    fn record_usage(&self, events: &[UsageEvent]) {
        self.inner.record_usage(events);
    }

    fn forget_source(&self, source: &str) {
        self.inner.forget_source(source);
    }

    fn token_buckets(&self, since: DateTime<Utc>) -> Vec<TokenBucket> {
        self.inner.token_buckets(since)
    }
}

// ================================================================== 额度 Agent

/// 一次预排好的读数：剩余百分比与重置时间。`None` 表示这次读到零个窗口。
#[derive(Clone)]
struct Script {
    remaining_pct: Option<f64>,
    reset_at: Option<DateTime<Utc>>,
}

impl Script {
    fn empty() -> Self {
        Self {
            remaining_pct: None,
            reset_at: None,
        }
    }

    fn window(remaining_pct: f64, reset_at: Option<DateTime<Utc>>) -> Self {
        Self {
            remaining_pct: Some(remaining_pct),
            reset_at,
        }
    }

    fn reading(&self, observed_at: DateTime<Utc>) -> QuotaReading {
        let windows = match self.remaining_pct {
            None => Vec::new(),
            Some(remaining) => vec![RawWindow {
                resets_at: self.reset_at,
                ..RawWindow::new(WINDOW_ID, 100.0 - remaining)
            }],
        };
        QuotaReading {
            windows,
            ..QuotaReading::new(observed_at)
        }
    }
}

/// adapter 自己给窗口起的 id；归一化后加厂商前缀变成 `claude:five_hour`。
const WINDOW_ID: &str = "five_hour";
const VENDOR: &str = "claude";

/// 按剧本一次一条地返回读数，并且只让指定的那一次等闸门。
///
/// 读的次数超过剧本长度时**停在最后一条**，不 panic：`read()` 的 panic 会被
/// `read_quota` 当成一次引擎失败悄悄吞掉，用例反而看不见自己编排错了。多读几次
/// 同一条读数不跨阈值，对断言无害。
struct ScriptedQuota {
    script: Vec<Script>,
    calls: AtomicUsize,
    /// 第几次 `read()` 要等闸门（从 0 数）。
    gate_at: usize,
    trap: Arc<Trap>,
}

#[async_trait]
impl QuotaCapability for ScriptedQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == self.gate_at {
            self.trap.wait_gate().await;
        }
        let index = call.min(self.script.len() - 1);
        let next = &self.script[index];
        // 观测时间对已宣布键没有影响（键只认窗口 id、阈值与 reset_at），
        // 但采样要按时间排，所以每次往后挪一秒。
        Ok(next.reading(t0() + TimeDelta::seconds(call as i64)))
    }
}

/// 只有额度能力的 adapter：没有活动能力，活动线于是每轮只做一件事——组装并发布报告，
/// 正好是本文件要观察的那一段。
struct QuotaOnlyAdapter {
    info: AgentInfo,
    quota: Arc<ScriptedQuota>,
}

#[async_trait]
impl AgentAdapter for QuotaOnlyAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, _platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        Ok(Some(Installation::default()))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        // 每轮探测都重新取一次能力，但返回的始终是同一个对象：剧本与调用计数
        // 必须跨轮延续。
        Some(Arc::clone(&self.quota) as Arc<dyn QuotaCapability>)
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        None
    }
}

// ===================================================================== Harness

struct Harness {
    scheduler: Scheduler,
    store: Arc<TrapStore>,
    trap: Arc<Trap>,
    outlet: Arc<RecordingOutlet>,
    platform: Arc<FakePlatform>,
}

impl Harness {
    /// `gate_at`：第几次 `read()` 要等闸门。
    fn new(script: impl IntoIterator<Item = Script>, gate_at: usize) -> Self {
        let trap = Arc::new(Trap::new());
        let store = Arc::new(TrapStore::new(Arc::clone(&trap)));
        let platform = Arc::new(FakePlatform::new());
        let outlet = Arc::new(RecordingOutlet::new("test"));
        let clock: Arc<dyn Clock> = Arc::new(TestClock::new(t0()));
        let adapter = Arc::new(QuotaOnlyAdapter {
            info: AgentInfo::new(VENDOR, "Claude Code"),
            quota: Arc::new(ScriptedQuota {
                script: script.into_iter().collect(),
                calls: AtomicUsize::new(0),
                gate_at,
                trap: Arc::clone(&trap),
            }),
        });
        let registry = Arc::new(AgentRegistry::new(
            vec![adapter as Arc<dyn AgentAdapter>],
            Arc::clone(&platform) as Arc<dyn Platform>,
            BTreeSet::new(),
        ));
        let scheduler = Scheduler::new(SchedulerConfig::new(
            registry,
            Arc::clone(&platform) as Arc<dyn Platform>,
            Arc::clone(&store) as Arc<dyn Store>,
            clock,
            vec![Arc::clone(&outlet) as Arc<dyn Outlet>],
            TEST_SECRET,
        ));
        Self {
            scheduler,
            store,
            trap,
            outlet,
            platform,
        }
    }

    /// 起跑并等额度线消化掉第一轮。
    async fn start(&self) {
        self.scheduler.start().await;
        self.scheduler.wait_quota_round().await;
    }

    /// 强制刷新：两条线各跑一轮，且都不受最小间隔约束。
    /// [`Scheduler::refresh`] 自己等两条线，所以返回即意味着两轮都收了尾。
    async fn refresh(&self) {
        self.scheduler.refresh().await;
    }

    async fn stop(&self) {
        self.scheduler.stop().await;
        self.platform.close();
    }

    fn quota_low_events(&self) -> Vec<HudEvent> {
        self.outlet
            .emitted()
            .into_iter()
            .filter(|event| event.kind == HudEventKind::QuotaLow)
            .collect()
    }
}

/// 剩余 20% 那条告警在 `reset_at` 这个周期里的已宣布键。
///
/// 故意在用例里按格式拼而不调 `quota_announced_key`：断言的是「Store 里到底留没留下
/// 这把键」，用被测代码自己的拼法去断言，拼法一起错了就看不出来。
fn low_key(reset_at: Option<DateTime<Utc>>) -> String {
    let period = match reset_at {
        None => "none".to_string(),
        Some(at) => at.timestamp_micros().to_string(),
    };
    format!("quota:{VENDOR}:{WINDOW_ID}:20:{period}")
}

// ====================================================================== 用例

/// 启动后的**第一次成功读数**：状态里还一个窗口都没有，`publish_report` 因此按
/// `keep_all_of` 分支、用它自己那份陈旧的 `announced()` 快照决定保留谁。
///
/// 撤掉 `read_quota` 里那把 `publish` 锁，这一条会红在第一个断言上（键被裁掉），
/// 一路放过去则红在最后一个断言上（同一条 `QuotaLow` 发了两遍）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_successful_read_survives_a_concurrent_prune() {
    let harness = Harness::new(
        [
            // 第 0 次（起跑那轮）：读到零个窗口，于是状态里的窗口列表仍是空的。
            Script::empty(),
            // 第 1 次（闸门那次）：剩余 15%，跨过 20% 阈值，记下 low_key(None)。
            Script::window(15.0, None),
            // 第 2 次：回到 50%，不跨阈值——第 3 次才可能重新「跨过」。
            Script::window(50.0, None),
            // 第 3 次：又掉到 15%。键还在就该被去重挡住，键没了就再发一遍。
            Script::window(15.0, None),
        ],
        1,
    );

    harness.start().await;
    assert!(
        harness.store.announced().is_empty(),
        "起跑那轮读到零个窗口，不该有任何已宣布键"
    );

    harness.trap.arm();
    harness.refresh().await;

    assert!(
        harness.store.announced().contains(&low_key(None)),
        "额度线刚记下的键被活动线按旧窗口算出的 keep 裁掉了：{:?}",
        harness.store.announced()
    );
    assert_eq!(harness.quota_low_events().len(), 1, "第一次跨阈值该发一条");

    harness.refresh().await;
    harness.refresh().await;

    assert_eq!(
        harness.quota_low_events().len(),
        1,
        "同一窗口同一重置周期只该发一条 QuotaLow，实际发了 {:?}",
        harness.quota_low_events()
    );

    harness.stop().await;
}

/// 窗口翻转那一刻：`reset_at` 变成下一个周期，已宣布键随之改名，而活动线手里的
/// `keep` 还是按**上一个**周期的 `reset_at` 算出来的。
///
/// 这是 2026-09-20 架构审查 A3 原文描述的那条交错。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn window_rollover_survives_a_concurrent_prune() {
    let first_period = t0() + TimeDelta::hours(5);
    let second_period = t0() + TimeDelta::hours(10);
    let harness = Harness::new(
        [
            // 第 0 次：上一个周期，额度还很足，不跨阈值。
            Script::window(100.0, Some(first_period)),
            // 第 1 次（闸门那次）：周期翻到下一个，且已经掉到 15%——跨过 20%，
            // 记下 low_key(second_period)。活动线手里的窗口还是上一个周期的。
            Script::window(15.0, Some(second_period)),
            Script::window(50.0, Some(second_period)),
            Script::window(15.0, Some(second_period)),
        ],
        1,
    );

    harness.start().await;
    assert!(
        harness.store.announced().is_empty(),
        "起跑那轮额度还很足，不该有任何已宣布键"
    );

    harness.trap.arm();
    harness.refresh().await;

    assert!(
        harness
            .store
            .announced()
            .contains(&low_key(Some(second_period))),
        "翻转后新记下的键被按旧周期算出的 keep 裁掉了：{:?}",
        harness.store.announced()
    );
    assert_eq!(
        harness.quota_low_events().len(),
        1,
        "翻转后第一次跨阈值该发一条"
    );

    harness.refresh().await;
    harness.refresh().await;

    assert_eq!(
        harness.quota_low_events().len(),
        1,
        "同一窗口同一重置周期只该发一条 QuotaLow，实际发了 {:?}",
        harness.quota_low_events()
    );

    harness.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waits_for_an_in_flight_publish_to_finish_committing() {
    check_stop_during_publish(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_waiting_for_publish_can_be_cancelled_by_timeout() {
    check_stop_during_publish(true).await;
}

async fn check_stop_during_publish(check_timeout: bool) {
    use std::sync::atomic::AtomicBool;
    let armed = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let store = Arc::new(HookedStore::new(StoreHooks {
        before_prune_announced: Some(Box::new({
            let armed = Arc::clone(&armed);
            let entered = Arc::clone(&entered);
            let release = Arc::clone(&release);
            move |_| {
                if armed.swap(false, Ordering::SeqCst) {
                    entered.notify_one();
                    tokio::task::block_in_place(|| {
                        let (lock, changed) = &*release;
                        let ready = lock.lock().unwrap();
                        let (ready, _) = changed
                            .wait_timeout_while(ready, GATE_TIMEOUT, |v| !*v)
                            .unwrap();
                        assert!(*ready, "测试必须释放发布闸门");
                    });
                }
            }
        })),
        ..Default::default()
    }));
    let platform = Arc::new(FakePlatform::new());
    let registry = Arc::new(AgentRegistry::new(
        vec![],
        platform.clone(),
        BTreeSet::new(),
    ));
    let scheduler = Arc::new(Scheduler::new(SchedulerConfig::new(
        registry,
        platform.clone(),
        store,
        Arc::new(TestClock::new(t0())),
        vec![],
        TEST_SECRET,
    )));
    scheduler.start().await;
    scheduler.wait_quota_round().await;
    armed.store(true, Ordering::SeqCst);
    let refreshing = tokio::spawn({
        let scheduler = Arc::clone(&scheduler);
        async move { scheduler.refresh().await }
    });
    tokio::time::timeout(GATE_TIMEOUT, entered.notified())
        .await
        .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let stopping = tokio::spawn({
        let scheduler = Arc::clone(&scheduler);
        let started = Arc::clone(&started);
        async move {
            started.notify_one();
            if check_timeout {
                tokio::time::timeout(Duration::from_millis(50), scheduler.stop())
                    .await
                    .is_err()
            } else {
                scheduler.stop().await;
                false
            }
        }
    });
    started.notified().await;
    // 发布仍卡在落库之前：stop 不能声称完成，但调用方必须能取消等待。
    tokio::time::sleep(Duration::from_millis(200)).await;
    let stopped_before_commit = stopping.is_finished();
    *release.0.lock().unwrap() = true;
    release.1.notify_all();
    let timed_out = tokio::time::timeout(GATE_TIMEOUT, stopping)
        .await
        .unwrap()
        .unwrap();
    // 被取消的 stop 没有宣称成功；发布完成后仍能正常再次停止。
    scheduler.stop().await;
    tokio::time::timeout(GATE_TIMEOUT, refreshing)
        .await
        .unwrap()
        .unwrap();
    platform.close();
    if check_timeout {
        assert!(timed_out, "等待发布锁阻塞了 timeout，超时未取消 stop");
        assert!(stopped_before_commit, "发布仍阻塞时 timeout 必须可以完成");
    } else {
        assert!(!stopped_before_commit, "stop 返回之后仍有旧轮提交");
    }
}
