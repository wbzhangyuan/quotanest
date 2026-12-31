//! [`Scheduler`] 的用例：两条线各自的触发与串行、失败退避、首轮全量回读（方案 B），
//! 以及一轮 panic 不许终结整条线。
//!
//! 两条测试基建上的约定：
//!
//! 1. 虚拟时间由 `#[tokio::test(start_paused = true)]` 驱动：所有任务都阻塞在定时器上
//!    时 tokio 才推进到下一个到期点，所以「把这段时间里被唤醒的两条线跑完」只要
//!    `clock.sleep(delta)` 一句，不必手写推进轮数。
//! 2. `Scheduler::start` **不等额度线**（额度线要拉子进程，不该挡启动），
//!    于是断言额度状态前需要一个确定的会合点，用 [`Scheduler::wait_quota_round`]。
//!    它排一个不带强制刷新的信号，所以不会凭空多读一次额度。
//!
//! # 为什么不用 `testing::FakeAgentAdapter`
//!
//! 那个假 adapter 是「固定答案」型的：一轮一轮都返回同一份证据。调度器的用例要的是
//! 「第二轮换一份证据」「先成功后失败」「记下调用顺序与并发峰值」，所以这里另写一个
//! 可编程的 [`TestAdapter`]。方案 B 那几条用的是真 [`FakeAgentAdapter`]，
//! 它的 `observed_offsets()` 正是为此存在。

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::application::{
    AgentRegistry, QUOTA_THRESHOLDS, Scheduler, SchedulerConfig, first_round_offset,
};
use quotanest_core::domain::{
    AgentInfo, Evidence, EvidenceKind, Installation, QuotaError, QuotaErrorKind, QuotaReading,
    QuotaSample, RawWindow, UsageEvent, quota_announced_key,
};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, AgentAdapter, Clock, OffsetLookup, Outlet, Platform,
    PortError, PortResult, QuotaCapability, ReadOffset, Store,
};
use quotanest_core::testing::fixtures::{t0, turn_evidence};
use quotanest_core::testing::{
    FakeAgentAdapter, FakePlatform, HookedStore, RecordingOutlet, StoreHooks, TokioClock,
};
use quotanest_protocol::messages::{HudEvent, HudEventKind};
use quotanest_protocol::models::{TokenBucket, UsageReport};

// ============================================================== 造数据的帮手

/// 归一化账号标识用的密钥，用例之间保持一致。
const TEST_SECRET: &str = "test-secret";

/// 造一条 token 证据。
fn tokens(session_id: &str, at: DateTime<Utc>, source: &str) -> Evidence {
    Evidence::new(
        session_id,
        at,
        EvidenceKind::TokensUsed {
            source: source.to_string(),
            key: "m:1".to_string(),
            model: "sonnet".to_string(),
            input: 100,
            output: 20,
            cache_read: 0,
            cache_write: 0,
        },
    )
}

/// 造一次单窗口的额度读数。
fn quota_reading(observed_at: DateTime<Utc>, used_percent: f64) -> QuotaReading {
    QuotaReading {
        windows: vec![RawWindow::new("five_hour", used_percent)],
        ..QuotaReading::new(observed_at)
    }
}

// ============================================================== RecordingStore

/// 记下每次调用的 [`Store`]，语义全部委托给 [`HookedStore`]（内层是 `MemoryStore`）。
///
/// 提交顺序（撤回 → 记账 → 落偏移）是应用层的硬规则，只能靠「谁先被调用」来断言，
/// 所以要这么一层。
struct RecordingStore {
    inner: HookedStore,
    calls: Arc<Mutex<Vec<String>>>,
    last_keep: Arc<Mutex<Option<BTreeSet<String>>>>,
}

impl RecordingStore {
    fn new() -> Self {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let last_keep = Arc::new(Mutex::new(None));
        let recorded_calls = calls.clone();
        let recorded_keep = last_keep.clone();
        let hooks = StoreHooks {
            on_call: Some(Box::new(move |call: &str| {
                recorded_calls.lock().unwrap().push(call.to_string());
            })),
            before_prune_announced: Some(Box::new(move |keep: &BTreeSet<String>| {
                *recorded_keep.lock().unwrap() = Some(keep.clone());
            })),
            ..Default::default()
        };
        Self {
            inner: HookedStore::new(hooks),
            calls,
            last_keep,
        }
    }

    /// 只保留这几种调用，顺序不变。
    fn only(&self, names: &[&str]) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| {
                names
                    .iter()
                    .any(|name| call.split(':').next() == Some(name))
            })
            .cloned()
            .collect()
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn last_keep(&self) -> BTreeSet<String> {
        self.last_keep.lock().unwrap().clone().unwrap_or_default()
    }
}

impl Store for RecordingStore {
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

// ================================================================ TestAdapter

type BoxedFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// 一轮活动采集的答案由用例现算。
type CollectHandler =
    Arc<dyn Fn(Arc<TestAgent>) -> BoxedFuture<PortResult<ActivityBatch>> + Send + Sync>;
/// 一次额度读取的答案由用例现算。
type ReadHandler =
    Arc<dyn Fn(Arc<TestAgent>) -> BoxedFuture<Result<QuotaReading, QuotaError>> + Send + Sync>;

/// 一个可编程 Agent 的全部可变状态。
///
/// 单独放在一个 `Arc` 里，是因为 [`AgentAdapter`] 的三个能力工厂拿不到 `Arc<Self>`，
/// 能力对象与 adapter 只能各持一份这个句柄——`FakeAgentAdapter` 也是这个办法。
struct TestAgent {
    info: AgentInfo,
    installation: Mutex<Option<Installation>>,
    detect_error: Mutex<Option<PortError>>,
    on_collect: Option<CollectHandler>,
    on_read: Option<ReadHandler>,
    watched_directories: Vec<String>,
    /// 每轮 `collect` 里要用回调问一遍的文件。真 adapter 读每个文件前都要问一次。
    ask_paths: Vec<String>,
    /// 历次问出来的答案，按顺序摊平。
    asked: Mutex<Vec<Option<ReadOffset>>>,
    collect_calls: AtomicUsize,
    read_calls: AtomicUsize,
    last_collect_now: Mutex<Option<DateTime<Utc>>>,
}

impl TestAgent {
    fn builder(id: &str) -> TestAgentBuilder {
        TestAgentBuilder {
            id: id.to_string(),
            installation: Some(Installation::default()),
            on_collect: None,
            on_read: None,
            watched_directories: Vec::new(),
            ask_paths: Vec::new(),
        }
    }

    fn set_installation(&self, installation: Option<Installation>) {
        *self.installation.lock().unwrap() = installation;
    }

    fn set_detect_error(&self, error: Option<PortError>) {
        *self.detect_error.lock().unwrap() = error;
    }

    fn collect_calls(&self) -> usize {
        self.collect_calls.load(Ordering::Relaxed)
    }

    fn read_calls(&self) -> usize {
        self.read_calls.load(Ordering::Relaxed)
    }

    fn asked(&self) -> Vec<Option<ReadOffset>> {
        self.asked.lock().unwrap().clone()
    }

    fn last_collect_now(&self) -> Option<DateTime<Utc>> {
        *self.last_collect_now.lock().unwrap()
    }
}

struct TestAgentBuilder {
    id: String,
    installation: Option<Installation>,
    on_collect: Option<CollectHandler>,
    on_read: Option<ReadHandler>,
    watched_directories: Vec<String>,
    ask_paths: Vec<String>,
}

impl TestAgentBuilder {
    fn installation(mut self, installation: Option<Installation>) -> Self {
        self.installation = installation;
        self
    }

    fn on_collect<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(Arc<TestAgent>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = PortResult<ActivityBatch>> + Send + 'static,
    {
        self.on_collect = Some(Arc::new(move |agent| Box::pin(handler(agent))));
        self
    }

    fn on_read<F, Fut>(mut self, handler: F) -> Self
    where
        F: Fn(Arc<TestAgent>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<QuotaReading, QuotaError>> + Send + 'static,
    {
        self.on_read = Some(Arc::new(move |agent| Box::pin(handler(agent))));
        self
    }

    fn watched_directories<S: Into<String>>(mut self, dirs: impl IntoIterator<Item = S>) -> Self {
        self.watched_directories = dirs.into_iter().map(Into::into).collect();
        self
    }

    fn ask_paths<S: Into<String>>(mut self, paths: impl IntoIterator<Item = S>) -> Self {
        self.ask_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    fn build(self) -> Arc<TestAgent> {
        Arc::new(TestAgent {
            info: AgentInfo::new(self.id.clone(), self.id),
            installation: Mutex::new(self.installation),
            detect_error: Mutex::new(None),
            on_collect: self.on_collect,
            on_read: self.on_read,
            watched_directories: self.watched_directories,
            ask_paths: self.ask_paths,
            asked: Mutex::new(Vec::new()),
            collect_calls: AtomicUsize::new(0),
            read_calls: AtomicUsize::new(0),
            last_collect_now: Mutex::new(None),
        })
    }
}

/// 每次调用都问用例要答案的 [`AgentAdapter`]。
struct TestAdapter {
    agent: Arc<TestAgent>,
}

impl TestAdapter {
    /// 造一个装好这个 Agent 的 adapter。返回 trait 对象而不是 `Self`：调用方要的
    /// 就是 `Arc<dyn AgentAdapter>`，中间那步具体类型没人用。
    fn wrap(agent: &Arc<TestAgent>) -> Arc<dyn AgentAdapter> {
        Arc::new(Self {
            agent: Arc::clone(agent),
        })
    }
}

#[async_trait]
impl AgentAdapter for TestAdapter {
    fn info(&self) -> &AgentInfo {
        &self.agent.info
    }

    async fn detect(&self, _platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        if let Some(error) = *self.agent.detect_error.lock().unwrap() {
            return Err(error);
        }
        Ok(self.agent.installation.lock().unwrap().clone())
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        self.agent.on_read.as_ref()?;
        Some(Arc::new(TestQuota {
            agent: Arc::clone(&self.agent),
        }))
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        self.agent.on_collect.as_ref()?;
        Some(Arc::new(TestActivity {
            agent: Arc::clone(&self.agent),
        }))
    }
}

struct TestQuota {
    agent: Arc<TestAgent>,
}

#[async_trait]
impl QuotaCapability for TestQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        self.agent.read_calls.fetch_add(1, Ordering::Relaxed);
        let handler = Arc::clone(self.agent.on_read.as_ref().expect("配了才会有额度能力"));
        handler(Arc::clone(&self.agent)).await
    }
}

struct TestActivity {
    agent: Arc<TestAgent>,
}

#[async_trait]
impl ActivityCapability for TestActivity {
    fn watched_directories(&self) -> &[String] {
        &self.agent.watched_directories
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        self.agent.collect_calls.fetch_add(1, Ordering::Relaxed);
        *self.agent.last_collect_now.lock().unwrap() = Some(now);
        // 真 adapter 读每个文件前都要问一次上次读到哪里；这里照做并记下答案，
        // 用例才能确认回调真的接在 Store 上（以及首轮有没有被方案 B 改写）。
        for path in &self.agent.ask_paths {
            let answer = offset_of(path);
            self.agent.asked.lock().unwrap().push(answer);
        }
        let handler = Arc::clone(self.agent.on_collect.as_ref().expect("配了才会有活动能力"));
        handler(Arc::clone(&self.agent)).await
    }
}

// =========================================================== 其它测试用假实现

/// 记录并发峰值的探针：被包住的那段代码同时有几个在跑。
///
/// 额度线要求「同一时刻绝不拉两个引擎」，这条只能靠峰值断言。
#[derive(Default)]
struct ConcurrencyProbe {
    counts: Mutex<(usize, usize)>,
}

impl ConcurrencyProbe {
    fn enter(&self) {
        let mut counts = self.counts.lock().unwrap();
        counts.0 += 1;
        counts.1 = counts.1.max(counts.0);
    }

    fn exit(&self) {
        self.counts.lock().unwrap().0 -= 1;
    }

    fn peak(&self) -> usize {
        self.counts.lock().unwrap().1
    }
}

/// 一个会在 `publish` 里 panic 的出口：模拟「出口实现自己炸了」。
///
/// `Outlet` 端口只说 publish / emit 是发送即忘，并没有要求实现不炸；
/// 它们又不返回 `Result`，所以「炸」只剩 panic 一种形态。
struct PanickingOutlet {
    broken: Mutex<bool>,
    attempts: AtomicUsize,
    published: Mutex<Vec<Arc<UsageReport>>>,
    status: tokio::sync::broadcast::Sender<quotanest_core::ports::OutletStatus>,
}

impl PanickingOutlet {
    fn new() -> Arc<Self> {
        let (status, _) = tokio::sync::broadcast::channel(8);
        Arc::new(Self {
            broken: Mutex::new(true),
            attempts: AtomicUsize::new(0),
            published: Mutex::new(Vec::new()),
            status,
        })
    }

    fn repair(&self) {
        *self.broken.lock().unwrap() = false;
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::Relaxed)
    }

    fn published(&self) -> usize {
        self.published.lock().unwrap().len()
    }
}

#[async_trait]
impl Outlet for PanickingOutlet {
    fn id(&self) -> &str {
        "broken"
    }

    async fn start(&self, _context: quotanest_core::ports::OutletContext) -> PortResult<()> {
        Ok(())
    }

    fn publish(&self, report: Arc<UsageReport>) {
        self.attempts.fetch_add(1, Ordering::Relaxed);
        assert!(!*self.broken.lock().unwrap(), "socket 写挂了");
        self.published.lock().unwrap().push(report);
    }

    fn emit(&self, _event: HudEvent) {}

    fn status(&self) -> tokio::sync::broadcast::Receiver<quotanest_core::ports::OutletStatus> {
        self.status.subscribe()
    }

    async fn stop(&self) -> PortResult<()> {
        Ok(())
    }
}

// ==================================================================== Harness

/// 一台装好的调度器加上它周围的假实现。
struct Harness {
    scheduler: Scheduler,
    store: Arc<RecordingStore>,
    platform: Arc<FakePlatform>,
    clock: Arc<dyn Clock>,
    outlet: Arc<RecordingOutlet>,
}

impl Harness {
    fn builder() -> HarnessBuilder {
        HarnessBuilder {
            agents: Vec::new(),
            store: None,
            platform: None,
            sweep: None,
        }
    }

    /// 起跑并等两条线都跑完一轮。
    async fn start(&self) {
        self.scheduler.start().await;
        self.scheduler.wait_quota_round().await;
    }

    /// 强制刷新；[`Scheduler::refresh`] 自己就等两条线。
    async fn refresh(&self) {
        self.scheduler.refresh().await;
    }

    /// 把虚拟时间往前推。这段时间里到期的定时器会被唤醒并跑完——tokio 只在所有任务
    /// 都阻塞在定时器上时才推进到下一个到期点，不需要另外「放行若干轮」。
    async fn advance(&self, delta: TimeDelta) {
        self.clock.sleep(delta).await;
    }

    /// 停下来并关掉平台还开着的目录监听流。
    async fn stop(&self) {
        self.scheduler.stop().await;
        self.platform.close();
    }

    /// 最近一次发布的报告。
    fn report(&self) -> Arc<UsageReport> {
        self.outlet
            .published()
            .last()
            .cloned()
            .expect("至少发布过一份报告")
    }

    fn emitted(&self) -> Vec<HudEvent> {
        self.outlet.emitted()
    }
}

struct HarnessBuilder {
    agents: Vec<Arc<TestAgent>>,
    store: Option<Arc<RecordingStore>>,
    platform: Option<Arc<FakePlatform>>,
    /// 兜底周期，不给就用生产默认的 60 秒。
    sweep: Option<TimeDelta>,
}

impl HarnessBuilder {
    fn agents(mut self, agents: impl IntoIterator<Item = Arc<TestAgent>>) -> Self {
        self.agents = agents.into_iter().collect();
        self
    }

    fn store(mut self, store: Arc<RecordingStore>) -> Self {
        self.store = Some(store);
        self
    }

    fn platform(mut self, platform: Arc<FakePlatform>) -> Self {
        self.platform = Some(platform);
        self
    }

    fn sweep(mut self, sweep: TimeDelta) -> Self {
        self.sweep = Some(sweep);
        self
    }

    fn build(self) -> Harness {
        let store = self
            .store
            .unwrap_or_else(|| Arc::new(RecordingStore::new()));
        let platform = self
            .platform
            .unwrap_or_else(|| Arc::new(FakePlatform::new()));
        let outlet = Arc::new(RecordingOutlet::new("test"));
        let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
        let adapters: Vec<Arc<dyn AgentAdapter>> =
            self.agents.iter().map(TestAdapter::wrap).collect();
        let registry = Arc::new(AgentRegistry::new(
            adapters,
            Arc::clone(&platform) as Arc<dyn Platform>,
            BTreeSet::new(),
        ));
        let mut config = SchedulerConfig::new(
            registry,
            Arc::clone(&platform) as Arc<dyn Platform>,
            Arc::clone(&store) as Arc<dyn Store>,
            Arc::clone(&clock),
            vec![Arc::clone(&outlet) as Arc<dyn Outlet>],
            TEST_SECRET,
        );
        if let Some(sweep) = self.sweep {
            config.activity_sweep = sweep;
        }
        let scheduler = Scheduler::new(config);
        Harness {
            scheduler,
            store,
            platform,
            clock,
            outlet,
        }
    }
}

/// 一份「什么都没读到」的空批次。
fn empty_batch() -> PortResult<ActivityBatch> {
    Ok(ActivityBatch::default())
}

// ============================================================= 用例：活动线

/// 一轮批次按 撤回 → 记账 → 落偏移 的顺序提交。
#[tokio::test(start_paused = true)]
async fn batch_is_committed_in_a_fixed_order() {
    let agent = TestAgent::builder("claude")
        .ask_paths(["/log/a.jsonl"])
        .on_collect(|_| async {
            let mut evidence = turn_evidence("s1", "t1", t0(), true);
            evidence.push(tokens("s1", t0(), "/log/a.jsonl"));
            Ok(ActivityBatch {
                evidence,
                offsets: BTreeMap::from([("/log/a.jsonl".to_string(), ReadOffset::new(120))]),
                reset_sources: vec!["/log/a.jsonl".to_string()],
            })
        })
        .build();
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.start().await;

    assert_eq!(
        harness
            .store
            .only(&["forgetSource", "recordUsage", "saveOffset"]),
        vec![
            "forgetSource:/log/a.jsonl",
            "recordUsage:1",
            "saveOffset:/log/a.jsonl"
        ]
    );
    // 状态机也被喂过：会话进了报告。它是纯内存的一步，与 Store 之间没有顺序风险，
    // 所以只断言「发生过」。
    assert_eq!(harness.report().sessions[0].id, "s1");
    assert_eq!(
        harness.store.inner.offset("/log/a.jsonl"),
        Some(ReadOffset::new(120))
    );
    assert_eq!(agent.last_collect_now(), Some(t0()));

    harness.refresh().await;
    // 偏移回调接的是 Store：第一轮（方案 B）问到「从 0 读」，第二轮问到上一轮落下的偏移。
    assert_eq!(agent.asked(), vec![None, Some(ReadOffset::new(120))]);

    harness.stop().await;
}

/// 先撤回再记账——重写的来源只留下本轮重读出来的那一份。
#[tokio::test(start_paused = true)]
async fn reset_before_record_keeps_only_this_round() {
    let store = Arc::new(RecordingStore::new());
    store.inner.record_usage(&[UsageEvent {
        source: "/log/a.jsonl".to_string(),
        key: "m:1".to_string(),
        session_id: Some("s1".to_string()),
        at: t0(),
        vendor: "claude".to_string(),
        model: "sonnet".to_string(),
        input: 999,
        output: 0,
        cache_read: 0,
        cache_write: 0,
    }]);
    let agent = TestAgent::builder("claude")
        .on_collect(|_| async {
            let mut evidence = turn_evidence("s1", "t1", t0(), true);
            evidence.push(tokens("s1", t0(), "/log/a.jsonl"));
            Ok(ActivityBatch {
                evidence,
                offsets: BTreeMap::from([("/log/a.jsonl".to_string(), ReadOffset::new(64))]),
                reset_sources: vec!["/log/a.jsonl".to_string()],
            })
        })
        .build();
    let harness = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    // 顺序反了的话：先记账再撤回，这个来源的贡献会被整条减掉，桶会是空的。
    let buckets = store.inner.token_buckets(t0() - TimeDelta::hours(1));
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].input, 100);
    assert_eq!(buckets[0].output, 20);
    assert_eq!(store.inner.usage_events().len(), 1);

    harness.stop().await;
}

/// 某个 Agent 的 collect 失败只跳过它，它的四步一步都不落。
#[tokio::test(start_paused = true)]
async fn failing_collect_skips_only_that_agent() {
    let broken = TestAgent::builder("alpha")
        .on_collect(|_| async { Err(PortError::new("PathNotFound")) })
        .build();
    let healthy = TestAgent::builder("beta")
        .on_collect(|_| async {
            let mut evidence = turn_evidence("b1", "bt1", t0(), true);
            evidence.push(tokens("b1", t0(), "/beta/a.jsonl"));
            Ok(ActivityBatch {
                evidence,
                offsets: BTreeMap::from([("/beta/a.jsonl".to_string(), ReadOffset::new(10))]),
                reset_sources: vec!["/beta/a.jsonl".to_string()],
            })
        })
        .build();
    let harness = Harness::builder()
        .agents([Arc::clone(&broken), healthy])
        .build();

    harness.start().await;

    // 提交类调用只有 beta 那三步：alpha 一步都没落。
    assert_eq!(
        harness
            .store
            .only(&["forgetSource", "recordUsage", "saveOffset"]),
        vec![
            "forgetSource:/beta/a.jsonl",
            "recordUsage:1",
            "saveOffset:/beta/a.jsonl"
        ]
    );
    assert_eq!(broken.collect_calls(), 1);
    assert_eq!(harness.report().sessions[0].vendor, "beta");

    harness.stop().await;
}

/// adapter 自己 panic 与它返回 `Err` 走同一条路——只跳过它这一轮。
///
/// 端口签名已经把「可预期的失败」收进 `PortResult`，剩下的只有 panic，所以单独钉一条。
#[tokio::test(start_paused = true)]
async fn panicking_collect_skips_only_that_agent() {
    let broken = TestAgent::builder("alpha")
        .on_collect(|_| async { panic!("日志读坏了") })
        .build();
    let healthy = TestAgent::builder("beta")
        .on_collect(|_| async {
            Ok(ActivityBatch {
                evidence: turn_evidence("b1", "bt1", t0(), true),
                ..ActivityBatch::default()
            })
        })
        .build();
    let harness = Harness::builder()
        .agents([Arc::clone(&broken), healthy])
        .build();

    harness.start().await;

    assert_eq!(broken.collect_calls(), 1);
    assert_eq!(
        harness.report().sessions[0].vendor,
        "beta",
        "alpha 炸了不影响 beta 这一轮"
    );

    harness.stop().await;
}

/// 同一份证据喂两轮，账本与桶都不变。
#[tokio::test(start_paused = true)]
async fn same_evidence_twice_leaves_the_ledger_unchanged() {
    let agent = TestAgent::builder("claude")
        .on_collect(|_| async {
            let mut evidence = turn_evidence("s1", "t1", t0(), true);
            evidence.push(tokens("s1", t0(), "/log/a.jsonl"));
            Ok(ActivityBatch {
                evidence,
                offsets: BTreeMap::from([("/log/a.jsonl".to_string(), ReadOffset::new(120))]),
                ..ActivityBatch::default()
            })
        })
        .build();
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();
    harness.start().await;

    let since = t0() - TimeDelta::hours(1);
    let first = harness.store.inner.token_buckets(since);
    assert_eq!(first.len(), 1);

    harness.refresh().await;

    assert_eq!(agent.collect_calls(), 2);
    assert_eq!(harness.store.inner.usage_events().len(), 1);
    assert_eq!(harness.store.inner.token_buckets(since), first);

    harness.stop().await;
}

/// 目录变化去抖 2 秒，兜底定时器每 60 秒也读一轮。
#[tokio::test(start_paused = true)]
async fn directory_changes_debounce_and_the_sweep_still_fires() {
    let agent = TestAgent::builder("claude")
        .on_collect(|_| async { empty_batch() })
        .watched_directories(["/watch"])
        .build();
    let platform = Arc::new(FakePlatform::builder().directories(["/watch"]).build());
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .platform(platform)
        .build();

    harness.start().await;
    assert_eq!(agent.collect_calls(), 1, "启动首轮");

    harness.platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::seconds(1)).await;
    assert_eq!(agent.collect_calls(), 1, "去抖窗口还没到");

    harness.advance(TimeDelta::milliseconds(1500)).await;
    assert_eq!(agent.collect_calls(), 2);

    // 去抖窗口内的连续变化合成一轮。
    harness.platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::seconds(1)).await;
    harness.platform.emit_change("/watch/b.jsonl");
    harness.advance(TimeDelta::seconds(1)).await;
    assert_eq!(agent.collect_calls(), 2);
    harness.advance(TimeDelta::milliseconds(1500)).await;
    assert_eq!(agent.collect_calls(), 3);

    // 此后没有任何变化，兜底定时器照样在 60 秒与 120 秒各读一轮。
    harness.advance(TimeDelta::seconds(55)).await;
    assert_eq!(agent.collect_calls(), 4);
    harness.advance(TimeDelta::seconds(60)).await;
    assert_eq!(agent.collect_calls(), 5);

    harness.stop().await;
}

/// 去抖窗口必须从**变化到达的那一刻**算起，不是从这条线上次醒来的时刻算起。
///
/// 上一条用例里每次变化都紧跟在上次唤醒之后一秒内，陈旧量始终小于窗口，守不住这条。
/// 这里先静默 10 秒（兜底 60 秒还没到，这条线一直睡着），再让变化到达：若实现拿的是
/// 进 `select!` 之前读的那个「现在」，`debounce_until` 会落在过去，去抖当场归零。
#[tokio::test(start_paused = true)]
async fn a_change_after_a_long_silence_still_waits_out_the_whole_window() {
    let agent = TestAgent::builder("claude")
        .on_collect(|_| async { empty_batch() })
        .watched_directories(["/watch"])
        .build();
    let platform = Arc::new(FakePlatform::builder().directories(["/watch"]).build());
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .platform(platform)
        .build();

    harness.start().await;
    assert_eq!(agent.collect_calls(), 1, "启动首轮");

    // 静默 10 秒：这条线一直睡在 60 秒的兜底定时器上，手里的「现在」因此陈旧 10 秒。
    harness.advance(TimeDelta::seconds(10)).await;
    assert_eq!(agent.collect_calls(), 1);

    harness.platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::seconds(1)).await;
    assert_eq!(
        agent.collect_calls(),
        1,
        "去抖窗口 2 秒，变化到达才 1 秒，这时不该采集"
    );
    harness.advance(TimeDelta::milliseconds(1500)).await;
    assert_eq!(agent.collect_calls(), 2);

    // 同一根因的第二个表现：连续变化时若拿上一次变化的时刻加窗口，窗口会系统性地
    // 短一个事件间隔。这里第二次变化落在第一次之后 1 秒，窗口必须从第二次重新算满。
    harness.platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::seconds(1)).await;
    harness.platform.emit_change("/watch/b.jsonl");
    harness.advance(TimeDelta::milliseconds(1500)).await;
    assert_eq!(
        agent.collect_calls(),
        2,
        "第二次变化把窗口整段往后推，2.5 秒时还不该采集"
    );
    harness.advance(TimeDelta::seconds(1)).await;
    assert_eq!(agent.collect_calls(), 3);

    harness.stop().await;
}

// ============================================================= 用例：额度线

/// 桌面默认值覆盖空闲节奏，并在读到当前账号后继续生效；显式值仍优先。
#[tokio::test(start_paused = true)]
async fn quota_fetch_default_is_sixty_seconds_for_unconfigured_accounts() {
    let agent = TestAgent::builder("codex")
        .on_read(|_| async {
            let mut reading = quota_reading(t0(), 10.0);
            reading.account_id = Some("account-a".into());
            Ok(reading)
        })
        .build();
    let harness = Harness::builder().agents([agent.clone()]).build();
    harness
        .scheduler
        .set_quota_fetch_rules(BTreeMap::new(), Some(60));
    harness.start().await;
    harness.advance(TimeDelta::seconds(61)).await;
    assert_eq!(agent.read_calls(), 2);
    let account = harness.report().accounts[0].key.clone();
    harness.scheduler.set_quota_fetch_rules(
        BTreeMap::from([(("codex".into(), Some(account)), 180)]),
        Some(60),
    );
    harness.advance(TimeDelta::seconds(178)).await;
    assert_eq!(agent.read_calls(), 2);
    harness.advance(TimeDelta::seconds(2)).await;
    assert_eq!(agent.read_calls(), 3);
    harness.stop().await;
}

/// 改间隔会打断旧等待；延长不提前读，清空恢复安静档，同时隔离其它来源。
#[tokio::test(start_paused = true)]
async fn quota_fetch_rules_reschedule_and_restore_default() {
    let make = |vendor| {
        TestAgent::builder(vendor)
            .on_read(|_| async { Ok(quota_reading(t0(), 10.0)) })
            .build()
    };
    let alpha = make("alpha");
    let beta = make("beta");
    let harness = Harness::builder()
        .agents([alpha.clone(), beta.clone()])
        .build();
    harness.start().await;
    harness.advance(TimeDelta::seconds(30)).await;
    harness
        .scheduler
        .set_quota_fetch_rules(BTreeMap::from([(("alpha".into(), None), 60)]), None);
    harness.advance(TimeDelta::seconds(31)).await;
    assert_eq!(alpha.read_calls(), 2, "无需等待原来的 300 秒定时器");
    assert_eq!(beta.read_calls(), 1);
    harness
        .scheduler
        .set_quota_fetch_rules(BTreeMap::from([(("alpha".into(), None), 180)]), None);
    harness.advance(TimeDelta::seconds(178)).await;
    assert_eq!(alpha.read_calls(), 2, "延长后原来的 60 秒时刻不再读取");
    harness.advance(TimeDelta::seconds(2)).await;
    assert_eq!(alpha.read_calls(), 3);
    harness
        .scheduler
        .set_quota_fetch_rules(BTreeMap::new(), None);
    harness.advance(TimeDelta::seconds(298)).await;
    assert_eq!(alpha.read_calls(), 3);
    harness.advance(TimeDelta::seconds(2)).await;
    assert_eq!(alpha.read_calls(), 4);
    assert_eq!(beta.read_calls(), 2);
    harness.stop().await;
}

/// 首轮读数确认账号后才能匹配；历史账号配置不影响当前账号。
#[tokio::test(start_paused = true)]
async fn quota_fetch_rules_match_current_account() {
    let agent = TestAgent::builder("claude")
        .on_read(|_| async {
            let mut reading = quota_reading(t0(), 10.0);
            reading.account_id = Some("account-a".into());
            Ok(reading)
        })
        .build();
    let harness = Harness::builder().agents([agent.clone()]).build();
    harness.scheduler.set_quota_fetch_rules(
        BTreeMap::from([(("claude".into(), Some("historical".into())), 60)]),
        None,
    );
    harness.start().await;
    harness.advance(TimeDelta::seconds(61)).await;
    assert_eq!(agent.read_calls(), 1);
    let account = harness.report().accounts[0].key.clone();
    harness.scheduler.set_quota_fetch_rules(
        BTreeMap::from([(("claude".into(), Some(account)), 60)]),
        None,
    );
    harness.scheduler.wait_quota_round().await;
    assert_eq!(agent.read_calls(), 2, "新间隔已经到期，保存后立即读取");
    harness.stop().await;
}

/// 失败仍退避，且不能缩短用户设置的较长间隔。
#[tokio::test(start_paused = true)]
async fn quota_fetch_rules_preserve_backoff_and_long_intervals() {
    for (seconds, expected) in [(60, 120), (1800, 1800)] {
        let agent = TestAgent::builder("claude")
            .on_read(|_| async { Err(QuotaError::new(QuotaErrorKind::Timeout)) })
            .build();
        let harness = Harness::builder().agents([agent.clone()]).build();
        harness
            .scheduler
            .set_quota_fetch_rules(BTreeMap::from([(("claude".into(), None), seconds)]), None);
        harness.start().await;
        harness.advance(TimeDelta::seconds(expected - 1)).await;
        assert_eq!(agent.read_calls(), 1);
        harness.advance(TimeDelta::seconds(2)).await;
        assert_eq!(agent.read_calls(), 2);
        harness.refresh().await;
        assert_eq!(agent.read_calls(), 3, "手动刷新保持原语义");
        harness.stop().await;
    }
}

/// 只在到期时读，且同一时刻绝不拉两个引擎。
#[tokio::test(start_paused = true)]
async fn quota_reads_only_when_due_and_never_two_engines_at_once() {
    static PROBE: std::sync::OnceLock<Arc<ConcurrencyProbe>> = std::sync::OnceLock::new();
    let probe = Arc::clone(PROBE.get_or_init(|| Arc::new(ConcurrencyProbe::default())));

    let make = |id: &str, probe: Arc<ConcurrencyProbe>, clock: Arc<dyn Clock>| {
        TestAgent::builder(id)
            .on_read(move |_| {
                let probe = Arc::clone(&probe);
                let clock = Arc::clone(&clock);
                async move {
                    probe.enter();
                    // 真引擎是子进程：这里故意让出两轮调度，串行被破坏的话峰值就会 > 1。
                    tokio::task::yield_now().await;
                    tokio::task::yield_now().await;
                    let reading = quota_reading(clock.now(), 10.0);
                    probe.exit();
                    Ok(reading)
                }
            })
            .build()
    };
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let alpha = make("alpha", Arc::clone(&probe), Arc::clone(&clock));
    let beta = make("beta", Arc::clone(&probe), Arc::clone(&clock));
    let harness = Harness::builder()
        .agents([Arc::clone(&alpha), Arc::clone(&beta)])
        .build();

    harness.start().await;
    assert_eq!(alpha.read_calls(), 1);
    assert_eq!(beta.read_calls(), 1);
    assert_eq!(probe.peak(), 1);

    harness.advance(TimeDelta::seconds(299)).await;
    assert_eq!(alpha.read_calls(), 1, "安静档 300 秒还没到");

    harness.advance(TimeDelta::seconds(2)).await;
    assert_eq!(alpha.read_calls(), 2);
    assert_eq!(beta.read_calls(), 2);
    assert_eq!(probe.peak(), 1);

    harness.stop().await;
}

/// 读取失败保留上次的窗口，记 notice，并让下次读取退避。
#[tokio::test(start_paused = true)]
async fn failed_read_keeps_last_windows_and_backs_off() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let read_at: Arc<Mutex<Vec<DateTime<Utc>>>> = Arc::new(Mutex::new(Vec::new()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let agent = {
        let (clock, read_at, attempts) = (
            Arc::clone(&clock),
            Arc::clone(&read_at),
            Arc::clone(&attempts),
        );
        TestAgent::builder("claude")
            .on_read(move |_| {
                let (clock, read_at, attempts) = (
                    Arc::clone(&clock),
                    Arc::clone(&read_at),
                    Arc::clone(&attempts),
                );
                async move {
                    read_at.lock().unwrap().push(clock.now());
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        return Ok(quota_reading(clock.now(), 40.0));
                    }
                    Err(QuotaError::with_detail(
                        QuotaErrorKind::EngineFailed,
                        "引擎挂了",
                    ))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;
    assert_eq!(harness.report().quotas[0].remaining_pct, 60.0);

    harness.advance(TimeDelta::seconds(700)).await;

    // 安静档 300 秒读第二次（失败）；此后退避 min_interval × 2^n：120、240 秒。
    assert_eq!(
        read_at.lock().unwrap().clone(),
        vec![
            t0(),
            t0() + TimeDelta::seconds(300),
            t0() + TimeDelta::seconds(420),
            t0() + TimeDelta::seconds(660),
        ]
    );
    // 上次成功的窗口原样保留，连观测时间一起。
    let report = harness.report();
    assert_eq!(report.quotas[0].remaining_pct, 60.0);
    assert_eq!(report.quotas[0].observed_at, t0());
    assert_eq!(
        report.notices.get("claude").map(String::as_str),
        Some("额度读取失败（引擎挂了）")
    );

    harness.stop().await;
}

/// 不是 QuotaError 的异常也只是一次读取失败，包成 engineFailed。
///
/// `QuotaCapability::read` 的错误类型已经钉死成 [`QuotaError`]，所以「别的失败」
/// 只剩 panic 一种走法，摘要用常量 `PanicInQuotaRead`——与
/// Registry 的 `PanicInCapabilityFactory` 同一套做法，notice 是出境通道，只放类型名
/// 级别的摘要。
#[tokio::test(start_paused = true)]
async fn panicking_engine_is_just_one_failed_read() {
    let agent = TestAgent::builder("claude")
        .on_read(|_| async { panic!("引擎没回话") })
        .build();
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;

    let report = harness.report();
    assert_eq!(
        report.notices.get("claude").map(String::as_str),
        Some("额度读取失败（PanicInQuotaRead）")
    );
    assert!(report.quotas.is_empty());

    harness.stop().await;
}

/// 强制刷新不受最小间隔约束。
#[tokio::test(start_paused = true)]
async fn forced_refresh_ignores_the_minimum_interval() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 10.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.start().await;
    assert_eq!(agent.read_calls(), 1);

    harness.refresh().await;
    assert_eq!(agent.read_calls(), 2, "一秒都没过，强制刷新照读");

    // 强制刷新只免这一次：之后仍按节奏走。
    harness.advance(TimeDelta::seconds(59)).await;
    assert_eq!(agent.read_calls(), 2);

    harness.stop().await;
}

/// 读数处于阈值以下时告警一次，同样的读数不再重发。
#[tokio::test(start_paused = true)]
async fn a_threshold_is_announced_once() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 85.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;
    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);

    harness.refresh().await;
    assert_eq!(
        harness.emitted().len(),
        1,
        "剩余仍处于阈值以下，但已宣布过，不重发"
    );

    // 应用层自己拼的保留键，必须与 quota_alerts 真记下来的那把字字相同。
    let key = quota_announced_key(&harness.report().quotas[0], 20.0);
    assert!(harness.store.inner.announced().contains(&key));

    harness.stop().await;
}

/// O-40：调高阈值后，即使读数没有变化，只要它已经落在新阈值以下就发一次；
/// 该阈值发过之后再读到同样的数不会重发。
#[tokio::test(start_paused = true)]
async fn raising_the_threshold_over_a_steady_reading_alerts_once() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 75.0)) } // 剩余恒为 25%
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;
    assert!(
        harness.emitted().is_empty(),
        "剩余 25% 高于默认阈值 20%，不该发"
    );

    harness.scheduler.set_warning_quota_percent(30);
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1, "剩余 25% 已经在新阈值 30% 以下");
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);

    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1, "同一把键已宣布过，不该重发");

    harness.stop().await;
}

/// 自定义阈值参与真实额度读取的事件判定与已宣布键，0% 仍独立保留。
#[tokio::test(start_paused = true)]
async fn configured_warning_threshold_controls_local_alerts() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |agent| {
                let clock = Arc::clone(&clock);
                async move {
                    Ok(quota_reading(
                        clock.now(),
                        if agent.read_calls() == 1 { 85.0 } else { 95.0 },
                    ))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();
    harness.scheduler.set_warning_quota_percent(10);
    assert_eq!(harness.scheduler.quota_thresholds(), [10.0, 0.0]);

    harness.start().await;
    assert!(harness.emitted().is_empty(), "剩余 15% 高于自定义阈值");
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);
    let key = quota_announced_key(&harness.report().quotas[0], 10.0);
    assert!(harness.store.inner.announced().contains(&key));
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1);

    harness.stop().await;
}

/// 当前账号没有规则时沿用全局阈值；别的账号的规则不串用。
#[tokio::test(start_paused = true)]
async fn account_without_rule_uses_global_threshold() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |agent| {
                let clock = Arc::clone(&clock);
                async move {
                    let used = if agent.read_calls() == 1 { 30.0 } else { 60.0 };
                    let mut reading = quota_reading(clock.now(), used);
                    reading.account_id = Some("account-a".into());
                    Ok(reading)
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();
    harness.scheduler.set_warning_quota_percent(50);
    harness.scheduler.set_warning_rules(BTreeMap::from([(
        ("claude".into(), Some("other-account".into())),
        Some(10),
    )]));
    harness.start().await;
    assert!(harness.emitted().is_empty());
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);
    harness.stop().await;
}

/// 当前账号的显式规则覆盖全局阈值；关闭偏低颜色时仍保留用尽告警。
#[tokio::test(start_paused = true)]
async fn account_warning_rule_controls_local_alerts() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |agent| {
                let clock = Arc::clone(&clock);
                async move {
                    let used = match agent.read_calls() {
                        1 => 30.0,
                        2 => 80.0,
                        _ => 100.0,
                    };
                    let mut reading = quota_reading(clock.now(), used);
                    reading.account_id = Some("account-a".into());
                    Ok(reading)
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();
    harness.scheduler.set_warning_quota_percent(10);
    harness.start().await;
    let key = harness.report().accounts[0].key.clone();
    harness.scheduler.set_warning_rules(BTreeMap::from([(
        ("claude".into(), Some(key.clone())),
        Some(25),
    )]));
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);

    harness
        .scheduler
        .set_warning_rules(BTreeMap::from([(("claude".into(), Some(key)), None)]));
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 2);
    assert_eq!(harness.emitted()[1].kind, HudEventKind::QuotaExhausted);
    harness.stop().await;
}

/// 规则显式设为 `None` 时只保留用尽告警：剩余从高于全局阈值掉到低于全局阈值但
/// 仍大于 0，不该发事件——专测 `thresholds_for` 的 `Some(None) => vec![0.0]`
/// 分支，别让它退回全局阈值又发一次「偏低」。
#[tokio::test(start_paused = true)]
async fn account_rule_none_skips_the_low_alert() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |agent| {
                let clock = Arc::clone(&clock);
                async move {
                    // 剩余 70%（高于全局阈值 20%）掉到剩余 10%（低于 20%，仍大于 0%）。
                    let used = if agent.read_calls() == 1 { 30.0 } else { 90.0 };
                    let mut reading = quota_reading(clock.now(), used);
                    reading.account_id = Some("account-a".into());
                    Ok(reading)
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();
    harness.start().await;
    assert!(harness.emitted().is_empty(), "剩余 70% 高于全局阈值");

    let key = harness.report().accounts[0].key.clone();
    harness
        .scheduler
        .set_warning_rules(BTreeMap::from([(("claude".into(), Some(key)), None)]));

    harness.refresh().await;
    assert!(
        harness.emitted().is_empty(),
        "规则 None 只保留用尽告警，剩余 10% 不该发 QuotaLow"
    );

    harness.stop().await;
}

/// 阈值改了又改不该让已经报过的提醒重发：剩余 15%、阈值 20 先报一次；阈值改成
/// 10 刷新一轮（不该丢掉 20 那把已宣布键），再改回 20 刷新一轮；用同一个 Store
/// 起一个全新的调度器（模拟进程重启）读到同样的剩余 15%，不该再报一遍。
///
/// 裁剪已宣布集合时若只按「当前配置的阈值」现算键，阈值改成 10 后 20 的键就会从
/// `keep` 里掉出去，被 `prune_announced` 裁掉——裁掉的键会让该窗口在本周期再次
/// 告知，所以 `keep` 必须保留本周期已宣布的全部阈值键，不只是当前配置的阈值。
#[tokio::test(start_paused = true)]
async fn changing_the_threshold_does_not_replay_an_old_alert() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let store = Arc::new(RecordingStore::new());
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 85.0)) }
            })
            .build()
    };
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;
    assert_eq!(harness.emitted().len(), 1, "剩余 15%，第一次跨过 20% 阈值");
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaLow);
    let key20 = quota_announced_key(&harness.report().quotas[0], 20.0);
    assert!(store.inner.announced().contains(&key20));

    harness.scheduler.set_warning_quota_percent(10);
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1, "剩余仍是 15%，没跨过新阈值 10%");
    assert!(
        store.inner.announced().contains(&key20),
        "阈值改成 10 不该把 20 那把已宣布键裁掉"
    );

    harness.scheduler.set_warning_quota_percent(20);
    harness.refresh().await;
    assert_eq!(harness.emitted().len(), 1, "改回 20 还是没有新的跨越");

    harness.stop().await;

    // 同一个 Store、全新的调度器：模拟进程重启后的第一次读数。
    let harness2 = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();
    harness2.start().await;
    assert_eq!(
        harness2.emitted().len(),
        0,
        "重启后剩余仍是 15%，20% 阈值早就报过，不该再报一遍"
    );
    harness2.stop().await;
}

/// 已宣布集合来自 Store——重启后不会把老阈值再报一遍。
#[tokio::test(start_paused = true)]
async fn the_announced_set_comes_from_the_store() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let store = Arc::new(RecordingStore::new());
    // 上一次运行留下的键，格式写死在这里当回归护栏。
    store.inner.mark_announced("quota:claude:five_hour:20:none");
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 85.0)) }
            })
            .build()
    };
    let harness = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    assert_eq!(harness.report().quotas[0].remaining_pct, 15.0);
    assert!(harness.emitted().is_empty());

    harness.stop().await;
}

/// 一个窗口都还没读到时，Store 里旧的额度告警键不会被裁掉。
#[tokio::test(start_paused = true)]
async fn old_quota_keys_survive_while_no_window_has_been_read() {
    let store = Arc::new(RecordingStore::new());
    store.inner.mark_announced("quota:claude:five_hour:20:none");
    store.inner.mark_announced("quota:codex:weekly:20:none");
    let agent = TestAgent::builder("claude")
        .on_read(|_| async { Err(QuotaError::new(QuotaErrorKind::Timeout)) })
        .build();
    let harness = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    // claude 这一轮没读到任何窗口，它的旧键先留着；codex 已经不在本次运行的 Agent
    // 集合里，它的键该裁掉。
    assert_eq!(
        store.inner.announced(),
        BTreeSet::from(["quota:claude:five_hour:20:none".to_string()])
    );

    harness.stop().await;
}

/// detect 偶发失败——该 Agent 的旧告警键留着，探测恢复后不重报。
#[tokio::test(start_paused = true)]
async fn a_flaky_detect_keeps_the_old_quota_keys() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 85.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.start().await;
    assert_eq!(harness.emitted().len(), 1, "第一次跨过 20% 阈值，报一条");
    let announced = harness.store.inner.announced();
    assert!(!announced.is_empty());

    // detect 要列目录、找可执行文件，随时可能失败一次。失败的这一轮该 Agent 整个
    // 从 agents 里消失，它的键不该跟着被裁掉。
    agent.set_detect_error(Some(PortError::new("ProcessStartFailed")));
    harness.advance(TimeDelta::minutes(10)).await;
    assert_eq!(
        harness.store.inner.announced(),
        announced,
        "探测出错不是「确认卸载」"
    );

    // 探测恢复：同一条告警不该再报一遍。
    agent.set_detect_error(None);
    let before = harness.emitted().len();
    harness.advance(TimeDelta::minutes(10)).await;
    assert_eq!(harness.emitted().len(), before);

    harness.stop().await;
}

/// 确认卸载（detect 返回 null）才丢掉这个 Agent 的旧告警键。
#[tokio::test(start_paused = true)]
async fn a_confirmed_uninstall_drops_the_quota_keys() {
    let store = Arc::new(RecordingStore::new());
    store.inner.mark_announced("quota:claude:five_hour:20:none");
    let agent = TestAgent::builder("claude")
        .installation(None)
        .on_read(|_| async { Err(QuotaError::new(QuotaErrorKind::Timeout)) })
        .build();
    let harness = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    assert!(
        store.inner.announced().is_empty(),
        "客户端卸了，它的键没有留着的理由"
    );

    harness.stop().await;
}

/// 剩余直接掉到 0 时只发一条耗尽事件，两个阈值都记进已宣布集合。
#[tokio::test(start_paused = true)]
async fn dropping_straight_to_zero_emits_one_exhausted_event() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 100.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;

    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(harness.emitted()[0].kind, HudEventKind::QuotaExhausted);
    let window = harness.report().quotas[0].clone();
    let announced = harness.store.inner.announced();
    for threshold in QUOTA_THRESHOLDS {
        assert!(announced.contains(&quota_announced_key(&window, threshold)));
    }

    harness.stop().await;
}

// ========================================================= 用例：报告与事件

/// 启动首轮只把已完成的回合记为已宣布，不发事件；第二轮新完成的照发。
#[tokio::test(start_paused = true)]
async fn the_first_round_suppresses_turn_events() {
    let round = Arc::new(AtomicUsize::new(0));
    let agent = {
        let round = Arc::clone(&round);
        TestAgent::builder("claude")
            .on_collect(move |_| {
                let round = Arc::clone(&round);
                async move {
                    let n = round.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut evidence = turn_evidence("s1", "t1", t0(), true);
                    if n >= 2 {
                        evidence.extend(turn_evidence("s2", "t2", t0(), true));
                    }
                    Ok(ActivityBatch {
                        evidence,
                        ..ActivityBatch::default()
                    })
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();

    harness.start().await;
    assert!(harness.emitted().is_empty(), "启动前就已完成的回合不通知");
    assert!(harness.store.inner.announced().contains("claude:s1:t1"));

    harness.refresh().await;

    assert_eq!(harness.emitted().len(), 1);
    let event = harness.emitted().remove(0);
    assert_eq!(event.kind, HudEventKind::TurnCompleted);
    assert_eq!(event.session_id.as_deref(), Some("s2"));
    assert_eq!(event.vendor, "claude");

    harness.stop().await;
}

/// prune_announced 保留快照里的回合键与当前窗口各阈值的告警键，裁掉别的。
#[tokio::test(start_paused = true)]
async fn prune_announced_keeps_turn_and_quota_keys() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(|_| async {
                Ok(ActivityBatch {
                    evidence: turn_evidence("s1", "t1", t0(), true),
                    ..ActivityBatch::default()
                })
            })
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 50.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([agent]).build();
    harness.start().await;

    let window = harness.report().quotas[0].clone();
    let low = quota_announced_key(&window, 20.0);
    let exhausted = quota_announced_key(&window, 0.0);
    // 假装这两把额度键是上一次运行留下的，再塞一把早就该裁掉的回合键。
    harness.store.inner.mark_announced(&low);
    harness.store.inner.mark_announced(&exhausted);
    harness.store.inner.mark_announced("claude:gone:turn");

    harness.refresh().await;

    let expected = BTreeSet::from(["claude:s1:t1".to_string(), low.clone(), exhausted.clone()]);
    assert_eq!(harness.store.last_keep(), expected);
    assert_eq!(harness.store.inner.announced(), expected);

    harness.stop().await;
}

/// 报告按 adapter 顺序排切片，探测不到的 Agent 只留一条 notice。
#[tokio::test(start_paused = true)]
async fn slices_follow_adapter_order_and_a_missing_agent_gets_a_notice() {
    let present = TestAgent::builder("claude")
        .on_collect(|_| async {
            Ok(ActivityBatch {
                evidence: turn_evidence("s1", "t1", t0(), true),
                ..ActivityBatch::default()
            })
        })
        .build();
    let missing = TestAgent::builder("codex").installation(None).build();
    let harness = Harness::builder().agents([present, missing]).build();

    harness.start().await;

    let report = harness.report();
    assert_eq!(
        report.notices,
        BTreeMap::from([("codex".to_string(), "未安装客户端".to_string())])
    );
    assert_eq!(report.sessions[0].vendor, "claude");
    assert_eq!(report.generated_at, t0());
    assert!(harness.store.inner.retained_report().is_some());

    harness.stop().await;
}

// ================================================== 用例：Agent 集合的变化

/// 消失的 Agent 连状态机与窗口一起丢掉。
#[tokio::test(start_paused = true)]
async fn a_vanished_agent_loses_its_machine_and_windows() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let round = Arc::new(AtomicUsize::new(0));
    let attempts = Arc::new(AtomicUsize::new(0));
    let agent = {
        let (clock, round, attempts) = (
            Arc::clone(&clock),
            Arc::clone(&round),
            Arc::clone(&attempts),
        );
        TestAgent::builder("claude")
            .on_collect(move |_| {
                let round = Arc::clone(&round);
                async move {
                    // 只有第一轮有证据：会话还在不在，取决于状态机有没有被丢掉。
                    let n = round.fetch_add(1, Ordering::Relaxed) + 1;
                    Ok(ActivityBatch {
                        evidence: if n == 1 {
                            turn_evidence("s1", "t1", t0(), true)
                        } else {
                            Vec::new()
                        },
                        ..ActivityBatch::default()
                    })
                }
            })
            .on_read(move |_| {
                let (clock, attempts) = (Arc::clone(&clock), Arc::clone(&attempts));
                async move {
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        return Ok(quota_reading(clock.now(), 40.0));
                    }
                    Err(QuotaError::with_detail(
                        QuotaErrorKind::EngineFailed,
                        "引擎挂了",
                    ))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.start().await;
    assert_eq!(harness.report().sessions[0].id, "s1");
    assert_eq!(harness.report().quotas[0].remaining_pct, 60.0);

    // 客户端被卸载了。
    agent.set_installation(None);
    harness.scheduler.refresh_agents().await;
    harness.refresh().await;
    let report = harness.report();
    assert!(report.sessions.is_empty());
    assert!(report.quotas.is_empty());
    assert_eq!(
        report.notices.get("claude").map(String::as_str),
        Some("未安装客户端")
    );

    // 又装回来：是一台全新的状态机和空窗口，旧会话与旧读数都不复活。
    agent.set_installation(Some(Installation::default()));
    harness.scheduler.refresh_agents().await;
    harness.refresh().await;
    let report = harness.report();
    assert!(report.sessions.is_empty());
    assert!(report.quotas.is_empty());
    assert_eq!(
        report.notices.get("claude").map(String::as_str),
        Some("额度读取失败（引擎挂了）")
    );

    harness.stop().await;
}

/// 新装上的 Agent 不用重启就会被补进来。
#[tokio::test(start_paused = true)]
async fn a_newly_installed_agent_is_picked_up() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let beta = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("beta")
            .installation(None)
            .on_collect(|_| async {
                Ok(ActivityBatch {
                    evidence: turn_evidence("b1", "bt1", t0(), true),
                    ..ActivityBatch::default()
                })
            })
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 10.0)) }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&beta)]).build();

    harness.start().await;
    assert_eq!(
        harness.report().notices,
        BTreeMap::from([("beta".to_string(), "未安装客户端".to_string())])
    );
    assert_eq!(beta.read_calls(), 0);

    beta.set_installation(Some(Installation::default()));
    // 额度线每个周期前都会重新探测一次（周期 60 秒：一个能读额度的 Agent 都没有时
    // 按最小间隔醒来），下一次兜底采集在 120 秒。
    harness.advance(TimeDelta::seconds(121)).await;

    let report = harness.report();
    assert_eq!(report.sessions[0].id, "b1");
    assert_eq!(report.quotas.len(), 1);
    assert!(report.notices.is_empty());

    harness.stop().await;
}

/// 契约第四节第 2 条（活动线一侧）：`collect` 在飞的时候这个 Agent 被重新探测掉了，
/// 回来的那批证据必须整批丢掉。
///
/// 状态存在表里、按 vendor 取，所以比的是创建时分配的 id。
/// 少了这一句，证据就会喂进一台**新**状态机，卸载再装回来的
/// Agent 会诈尸显示上一轮的会话。
#[tokio::test(start_paused = true)]
async fn evidence_from_a_replaced_agent_is_discarded() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(move |_| {
                let clock = Arc::clone(&clock);
                async move {
                    // 这一轮读得慢，期间留出重新探测的窗口。
                    clock.sleep(TimeDelta::seconds(10)).await;
                    Ok(ActivityBatch {
                        evidence: turn_evidence("s1", "t1", t0(), true),
                        offsets: BTreeMap::from([(
                            "/log/a.jsonl".to_string(),
                            ReadOffset::new(120),
                        )]),
                        ..ActivityBatch::default()
                    })
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    tokio::join!(harness.start(), async {
        clock.sleep(TimeDelta::seconds(5)).await;
        // 卸载又装回来：`agents` 里换成了一台全新的状态机，id 也换了。
        agent.set_installation(None);
        harness.scheduler.refresh_agents().await;
        agent.set_installation(Some(Installation::default()));
        harness.scheduler.refresh_agents().await;
    });

    assert_eq!(agent.collect_calls(), 1);
    assert!(
        harness.report().sessions.is_empty(),
        "丢掉的状态机不该再收证据"
    );
    assert!(
        harness
            .store
            .only(&["saveOffset", "recordUsage"])
            .is_empty(),
        "整批丢掉：偏移与账本一步都不落"
    );

    harness.stop().await;
}

/// 契约第四节第 2 条（额度线一侧）：`read()` 在飞的时候这个 Agent 被重新探测掉了，
/// 回来的读数不该写到新状态上。
///
/// 第二次读取故意失败——失败只保留「上次成功的窗口」，所以报告里还有没有窗口，正好
/// 说明第一次那份被丢掉的读数有没有漏进去。
#[tokio::test(start_paused = true)]
async fn a_reading_for_a_replaced_agent_is_discarded() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let agent = {
        let (clock, attempts) = (Arc::clone(&clock), Arc::clone(&attempts));
        TestAgent::builder("claude")
            .on_read(move |_| {
                let (clock, attempts) = (Arc::clone(&clock), Arc::clone(&attempts));
                async move {
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        clock.sleep(TimeDelta::seconds(10)).await;
                        return Ok(quota_reading(clock.now(), 40.0));
                    }
                    Err(QuotaError::new(QuotaErrorKind::Timeout))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.scheduler.start().await;
    tokio::join!(harness.advance(TimeDelta::seconds(20)), async {
        clock.sleep(TimeDelta::seconds(5)).await;
        agent.set_installation(None);
        harness.scheduler.refresh_agents().await;
        agent.set_installation(Some(Installation::default()));
        harness.scheduler.refresh_agents().await;
    });

    assert!(agent.read_calls() >= 2, "丢掉一次之后还会按节奏再读");
    let report = harness.report();
    assert!(report.quotas.is_empty(), "被丢掉的那份读数不该写到新状态上");
    assert_eq!(
        report.notices.get("claude").map(String::as_str),
        Some("额度读取超时")
    );

    harness.stop().await;
}

/// 契约第四节第 4 条：两条线互不阻塞。
///
/// 额度引擎虚拟睡 120 秒（真引擎是子进程，卡住是常态）期间，活动线照样在 60 秒与
/// 120 秒各兜底一轮；而额度线全局串行，这 130 秒里只拉了一次引擎。
#[tokio::test(start_paused = true)]
async fn the_two_lines_do_not_block_each_other() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(|_| async { empty_batch() })
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move {
                    clock.sleep(TimeDelta::seconds(120)).await;
                    Ok(quota_reading(clock.now(), 10.0))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    // 这里不能走 `Harness::start`：它的会合点会一直等到额度线那一轮读完。
    harness.scheduler.start().await;
    assert_eq!(agent.collect_calls(), 1, "启动首轮");

    harness.advance(TimeDelta::seconds(130)).await;

    assert_eq!(
        agent.collect_calls(),
        3,
        "引擎卡着 120 秒，活动线照样在 60 秒与 120 秒各兜底一轮"
    );
    assert_eq!(
        agent.read_calls(),
        1,
        "额度线全局串行，同一时刻绝不拉两个引擎"
    );

    harness.stop().await;
}

/// 契约第四节第 2 条的第三处：读取**失败**的结果同样不许写到新状态机上。
///
/// 陈旧的 `quota_error` 与 `consecutive_failures` 落到新状态上，会让一台刚装回来的
/// Agent 平白背上一级退避。两条断言各钉一半：
///
/// * 没有任何一份报告把「旧实例」那次失败算到这个 Agent 头上（`quota_error`）；
/// * 之后的退避是 120 秒（失败一次）而不是 240 秒（失败两次），所以 140 秒里读满三次
///   （`consecutive_failures`）。
#[tokio::test(start_paused = true)]
async fn a_failed_read_for_a_replaced_agent_is_discarded() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let attempts = Arc::new(AtomicUsize::new(0));
    let agent = {
        let (clock, attempts) = (Arc::clone(&clock), Arc::clone(&attempts));
        TestAgent::builder("claude")
            .on_read(move |_| {
                let (clock, attempts) = (Arc::clone(&clock), Arc::clone(&attempts));
                async move {
                    if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                        // 这一次读得慢，期间留出重新探测的窗口，回来时已经物是人非。
                        clock.sleep(TimeDelta::seconds(10)).await;
                        return Err(QuotaError::with_detail(
                            QuotaErrorKind::EngineFailed,
                            "旧实例",
                        ));
                    }
                    Err(QuotaError::with_detail(
                        QuotaErrorKind::EngineFailed,
                        "新实例",
                    ))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.scheduler.start().await;
    tokio::join!(harness.advance(TimeDelta::seconds(140)), async {
        clock.sleep(TimeDelta::seconds(5)).await;
        agent.set_installation(None);
        harness.scheduler.refresh_agents().await;
        agent.set_installation(Some(Installation::default()));
        harness.scheduler.refresh_agents().await;
    });

    let stale = "额度读取失败（旧实例）";
    assert!(
        harness.outlet.published().iter().all(|report| report
            .notices
            .get("claude")
            .map(String::as_str)
            != Some(stale)),
        "陈旧的失败不该记到新状态头上，实际有报告写着它"
    );
    // 新状态「从没读过」，t0+10 丢掉那次之后立刻再读一次（失败一次 → 退避 120 秒），
    // 于是 t0+130 还能再读第三次。若陈旧的失败计数漏了进来，退避就是 240 秒，只读两次。
    assert_eq!(
        agent.read_calls(),
        3,
        "新状态不该背上陈旧的退避档：应在 t0+10 与 t0+130 各再读一次"
    );

    harness.stop().await;
}

// ============================================ 用例：停了再起，跨启动的残留要清掉

/// 契约第五节：`stop()` 复位首轮标志，所以「停了再起」也走一次全量回读加 suppress。
///
/// 一个标志管两件事，这里一并钉住：重启后的那一轮既问到 `bytes == 0`，又不发回合事件。
#[tokio::test(start_paused = true)]
async fn restarting_replays_a_first_round() {
    let round = Arc::new(AtomicUsize::new(0));
    let agent = {
        let round = Arc::clone(&round);
        TestAgent::builder("claude")
            .ask_paths(["/log/a.jsonl"])
            .on_collect(move |_| {
                let round = Arc::clone(&round);
                async move {
                    // 第 n 轮累计看到 s1..sn，每个都是已完成的回合。
                    let n = round.fetch_add(1, Ordering::Relaxed) + 1;
                    let evidence = (1..=n)
                        .flat_map(|i| turn_evidence(&format!("s{i}"), &format!("t{i}"), t0(), true))
                        .collect();
                    let bytes = 100 * n as u64;
                    Ok(ActivityBatch {
                        evidence,
                        offsets: BTreeMap::from([(
                            "/log/a.jsonl".to_string(),
                            ReadOffset::with_stat(bytes, bytes, t0()),
                        )]),
                        ..ActivityBatch::default()
                    })
                }
            })
            .build()
    };
    let store = Arc::new(RecordingStore::new());
    // 上一次运行留下的偏移：没有它就分不清「归零了」和「本来就没有」。
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::with_stat(500, 500, t0()));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .store(store)
        .build();

    harness.start().await;
    assert_eq!(agent.asked()[0].as_ref().map(|o| o.bytes), Some(0));
    assert!(harness.emitted().is_empty(), "首轮 suppress");

    harness.refresh().await;
    assert_eq!(
        agent.asked()[1].as_ref().map(|o| o.bytes),
        Some(100),
        "第二轮接上真偏移"
    );
    assert_eq!(harness.emitted().len(), 1, "第二轮新完成的 s2 照发");

    harness.scheduler.stop().await;
    harness.scheduler.start().await;

    assert_eq!(
        agent.asked()[2].as_ref().map(|o| o.bytes),
        Some(0),
        "停了再起也走一次全量回读"
    );
    assert_eq!(
        harness.emitted().len(),
        1,
        "重启首轮同样 suppress：停机期间完成的 s3 只记为已宣布，不通知"
    );

    harness.stop().await;
}

/// 契约第五节的另一半：停机前算好却没发出去的额度告警，不该在下一次启动时补发。
///
/// 造法：两个 Agent 都到期，第一个当场算出告警塞进待发队列，第二个的引擎卡住；趁它卡
/// 着把调度器停掉——这一轮因此在 `publish_report` 的 `stopped` 判断处掉头，队列里的告警
/// 没人取走。`stop()` 不清空它的话，重启后第一份报告就会把它补发出去。
#[tokio::test(start_paused = true)]
async fn stopping_drops_the_alerts_that_never_went_out() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let alerting = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("alpha")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 85.0)) }
            })
            .build()
    };
    let slow = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("beta")
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move {
                    clock.sleep(TimeDelta::seconds(60)).await;
                    Ok(quota_reading(clock.now(), 10.0))
                }
            })
            .build()
    };
    let harness = Harness::builder()
        .agents([Arc::clone(&alerting), slow])
        .build();

    harness.scheduler.start().await;
    // alpha 已经读完并算出告警，beta 还卡在引擎里。
    harness.advance(TimeDelta::seconds(5)).await;
    assert_eq!(alerting.read_calls(), 1);
    assert!(
        harness.emitted().is_empty(),
        "这一轮还没走到发布，告警还在队列里"
    );

    harness.scheduler.stop().await;
    harness.advance(TimeDelta::seconds(120)).await;
    assert!(harness.emitted().is_empty(), "停了就没人再发");

    harness.scheduler.start().await;
    harness.advance(TimeDelta::seconds(5)).await;

    assert!(
        harness.emitted().is_empty(),
        "停机前没发出去的告警不该在重启后补发，实际发了 {:?}",
        harness.emitted()
    );

    harness.stop().await;
}

// ================================================ 用例：一轮塌了不掀翻进程

/// 出口 publish 抛异常——这一轮丢掉，两条线照常接着跑。
///
/// 契约第四节点名要求的那条：**某一轮 panic 之后这条线仍然活着，下一个信号照常再跑
/// 一轮**。两条线是 `tokio::spawn` 出来的任务，一轮也单独 spawn，panic 在
/// `JoinHandle` 的 `Err(JoinError)` 上收敛，循环本身毫发无伤。
#[tokio::test(start_paused = true)]
async fn a_panicking_round_does_not_kill_the_line() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(|_| async { empty_batch() })
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 10.0)) }
            })
            .build()
    };
    let outlet = PanickingOutlet::new();
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let registry = Arc::new(AgentRegistry::new(
        vec![TestAdapter::wrap(&agent)],
        Arc::clone(&platform),
        BTreeSet::new(),
    ));
    let scheduler = Scheduler::new(SchedulerConfig::new(
        registry,
        platform,
        Arc::new(RecordingStore::new()) as Arc<dyn Store>,
        Arc::clone(&clock),
        vec![Arc::clone(&outlet) as Arc<dyn Outlet>],
        TEST_SECRET,
    ));

    scheduler.start().await;
    clock.sleep(TimeDelta::minutes(10)).await;

    // 10 分钟里活动线兜底 9 次、额度线按安静档醒 2 次，加上启动首轮——一轮塌了
    // 之后每一个后续信号都照常再跑一轮，才可能攒到这个数。
    assert!(
        outlet.attempts() >= 10,
        "塌了一轮之后还得继续跑，实际只试了 {} 次",
        outlet.attempts()
    );
    assert!(agent.collect_calls() > 0);
    assert_eq!(outlet.published(), 0, "这期间一份报告都没真发出去");

    // 出口不再炸之后，下一轮要能正常发出去。
    outlet.repair();
    scheduler.refresh().await;
    assert!(outlet.published() > 0);

    scheduler.stop().await;
}

// ==================================================================== 用例：停止

/// 停止后定时器不再触发，也不再有人动 Store 和出口。
///
/// [`Clock`] 端口没有定时器登记表（`sleep` 的 future 被 drop 就是取消），
/// 所以断言可观察的结果：停了之后计数一个不动。
#[tokio::test(start_paused = true)]
async fn stop_silences_both_lines() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(|_| async { empty_batch() })
            .on_read(move |_| {
                let clock = Arc::clone(&clock);
                async move { Ok(quota_reading(clock.now(), 10.0)) }
            })
            .watched_directories(["/watch"])
            .build()
    };
    let platform = Arc::new(FakePlatform::builder().directories(["/watch"]).build());
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .platform(Arc::clone(&platform))
        .build();
    harness.start().await;

    harness.scheduler.stop().await;

    let collects = agent.collect_calls();
    let reads = agent.read_calls();
    let calls = harness.store.call_count();
    let published = harness.outlet.published().len();

    platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::minutes(10)).await;

    assert_eq!(agent.collect_calls(), collects);
    assert_eq!(agent.read_calls(), reads);
    assert_eq!(harness.store.call_count(), calls);
    assert_eq!(harness.outlet.published().len(), published);

    platform.close();
}

/// 兜底定时器按睡醒时刻追赶，不把错过的周期一轮一轮补回来。
///
/// 造法：兜底周期 1 秒，第一轮的 `collect` 虚拟睡 5 秒——回来时已经错过 4 个周期。
/// 到期时刻只加一个周期的话它停在过去，下一圈 `sleep(负数)` 立刻返回，于是错过几个
/// 周期就背靠背补跑几轮；兜底只该保证「别漏读」，不该把欠的都补上。
#[tokio::test(start_paused = true)]
async fn the_sweep_timer_catches_up_instead_of_replaying_missed_periods() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let agent = {
        let clock = Arc::clone(&clock);
        TestAgent::builder("claude")
            .on_collect(move |agent| {
                let clock = Arc::clone(&clock);
                async move {
                    // 只有第一轮慢，它一个人就把到期时刻甩在身后 4 个周期。
                    if agent.collect_calls() == 1 {
                        clock.sleep(TimeDelta::seconds(5)).await;
                    }
                    empty_batch()
                }
            })
            .build()
    };
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .sweep(TimeDelta::seconds(1))
        .build();

    harness.scheduler.start().await;
    harness.advance(TimeDelta::seconds(5)).await;

    // 起跑那一轮 + 睡醒后的一轮 + 之后每秒一轮。补跑的话会多出错过的那 4 个周期。
    assert!(
        agent.collect_calls() <= 8,
        "兜底轮次 {} 偏多，错过的周期被背靠背补跑了",
        agent.collect_calls()
    );

    harness.stop().await;
}

/// 停机期间还在途的那一轮，不许在重新起跑之后提交。
///
/// `stopped` 一个人挡不住它：[`Scheduler::start`] 会把 `stopped` 复位，在途的那一轮
/// await 回来时看到的是 `false`，于是照旧落偏移、照旧把首轮标志置上，新一轮的
/// 「全量回读 + suppress」就被它顶掉了。所以比的是世代号。
///
/// 造法：第二轮的 `collect` 挂在一个 oneshot 上 → `stop` → `start`（新首轮跑完）→
/// 才放行那个 `collect`。旧轮带的是偏移 500 与一个已完成的回合，两样都不许出现。
#[tokio::test(start_paused = true)]
async fn a_round_in_flight_across_a_restart_commits_nothing() {
    let (release, gate) = tokio::sync::oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let agent = {
        let gate = Arc::clone(&gate);
        TestAgent::builder("claude")
            .ask_paths(["/log/a.jsonl"])
            .on_collect(move |agent| {
                let gate = Arc::clone(&gate);
                async move {
                    if agent.collect_calls() != 2 {
                        // 其余各轮：什么都没读到，只落一个小偏移。
                        return Ok(ActivityBatch {
                            offsets: BTreeMap::from([(
                                "/log/a.jsonl".to_string(),
                                ReadOffset::new(100),
                            )]),
                            ..ActivityBatch::default()
                        });
                    }
                    let gate = gate.lock().unwrap().take().expect("只有第二轮挂闸门");
                    let _ = gate.await;
                    Ok(ActivityBatch {
                        evidence: turn_evidence("s9", "t9", t0(), true),
                        offsets: BTreeMap::from([(
                            "/log/a.jsonl".to_string(),
                            ReadOffset::new(500),
                        )]),
                        ..ActivityBatch::default()
                    })
                }
            })
            .build()
    };
    let store = Arc::new(RecordingStore::new());
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .store(Arc::clone(&store))
        .sweep(TimeDelta::seconds(1))
        .build();

    harness.scheduler.start().await;
    // 兜底定时器把第二轮催起来，它挂在闸门上。
    harness.advance(TimeDelta::seconds(1)).await;
    while agent.collect_calls() < 2 {
        tokio::task::yield_now().await;
    }

    harness.scheduler.stop().await;
    harness.scheduler.start().await;
    assert_eq!(
        agent
            .asked()
            .last()
            .and_then(|o| o.as_ref())
            .map(|o| o.bytes),
        Some(0),
        "重启后的首轮仍然从 0 全量回读"
    );

    let _ = release.send(());
    harness.advance(TimeDelta::milliseconds(500)).await;

    assert_eq!(
        store
            .inner
            .offset("/log/a.jsonl")
            .map(|offset| offset.bytes),
        Some(100),
        "旧轮的偏移不许落下来"
    );
    assert!(
        harness.emitted().is_empty(),
        "旧轮的证据不许喂进状态机，也就不该有回合事件：{:?}",
        harness.emitted()
    );

    harness.stop().await;
}

/// 停机期间还在途的那一次额度读取，不许把「上次读取时刻」记到新一轮头上。
///
/// `last_read_at` 是最小间隔与周期的基准。旧轮 await 回来时已经是下一个世代了，
/// 它若把自己收尾的时刻写进去，新一轮刚读完的那次就被当成没读过、下一次读取被白白
/// 往后推一个周期——用户看到额度停更，日志里却一切正常。
///
/// 造法：第 2 次 `read()` 挂在闸门上 → t0+301 停机并立刻 `start()`（新一轮当场完成
/// 第 3 次读取，下一次该在 t0+601）→ t0+501 才放行旧轮。旧轮若记上 t0+501，
/// 第 4 次读取就会被推到 t0+801。
#[tokio::test(start_paused = true)]
async fn a_quota_read_in_flight_across_a_restart_does_not_move_the_next_read() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let read_at: Arc<Mutex<Vec<DateTime<Utc>>>> = Arc::new(Mutex::new(Vec::new()));
    let (release, gate) = tokio::sync::oneshot::channel::<()>();
    let gate = Arc::new(Mutex::new(Some(gate)));
    let agent = {
        let clock = Arc::clone(&clock);
        let read_at = Arc::clone(&read_at);
        let gate = Arc::clone(&gate);
        TestAgent::builder("claude")
            .on_read(move |agent| {
                let clock = Arc::clone(&clock);
                let read_at = Arc::clone(&read_at);
                let gate = Arc::clone(&gate);
                async move {
                    read_at.lock().unwrap().push(clock.now());
                    if agent.read_calls() == 2 {
                        let gate = gate.lock().unwrap().take().expect("只有第二次挂闸门");
                        let _ = gate.await;
                    }
                    Ok(quota_reading(clock.now(), 10.0))
                }
            })
            .build()
    };
    let harness = Harness::builder().agents([Arc::clone(&agent)]).build();

    harness.start().await;
    assert_eq!(agent.read_calls(), 1);

    // 安静档到期，第 2 次读取挂在闸门上。
    harness.advance(TimeDelta::seconds(300)).await;
    while agent.read_calls() < 2 {
        tokio::task::yield_now().await;
    }
    harness.advance(TimeDelta::seconds(1)).await;

    harness.scheduler.stop().await;
    harness.start().await;
    assert_eq!(agent.read_calls(), 3, "重启后的新一轮当场读一次");

    // 旧轮直到 t0+501 才收尾。
    harness.advance(TimeDelta::seconds(200)).await;
    let _ = release.send(());
    // 推到 t0+802：既跨过了该有的 t0+601（正好停在到期点上，谁先谁后没有保证），
    // 也跨过了旧轮记了 last_read_at 才会有的 t0+801——让失败时直接看见被推后的读数。
    harness.advance(TimeDelta::seconds(301)).await;

    assert_eq!(
        read_at.lock().unwrap().as_slice(),
        [
            t0(),
            t0() + TimeDelta::seconds(300),
            t0() + TimeDelta::seconds(301),
            t0() + TimeDelta::seconds(601),
        ],
        "第 4 次读取该按新一轮的 t0+301 加一个安静档算；落在 t0+801 就是旧轮记了 last_read_at"
    );

    harness.stop().await;
}

// ================================================================ 用例：方案 B

/// 方案 B 的具名函数本身（R1）：只清窗口内的偏移。存的 `modified` 不早于 `now - history`
/// 或为空 → `bytes` 归零，`size` 与 `modified` 原样；窗口外原样返回；没有偏移还是没有。
#[test]
fn first_round_offset_clears_only_offsets_inside_the_window() {
    let history = TimeDelta::hours(24);
    let inside = t0() - TimeDelta::hours(1);
    assert_eq!(first_round_offset(None, t0(), history), None);
    let carried = |bytes| {
        ReadOffset::with_stat(bytes, 500, inside)
            .with_identity(Some(42))
            .with_state(Some("translator".to_string()))
    };
    assert_eq!(
        first_round_offset(Some(carried(500)), t0(), history),
        Some(carried(0)),
        "窗口内：从头重读，重建状态机；只清已读字节，身份与翻译状态原样保留"
    );
    assert_eq!(
        first_round_offset(
            Some(ReadOffset::with_stat(500, 500, t0() - history)),
            t0(),
            history
        )
        .map(|offset| offset.bytes),
        Some(0),
        "边界与 prune 一致：正好在 now - history 上算窗口内"
    );
    let outside = ReadOffset::with_stat(500, 500, t0() - history - TimeDelta::seconds(1));
    assert_eq!(
        first_round_offset(Some(outside.clone()), t0(), history),
        Some(outside),
        "窗口外：原样续读，首轮不把全部历史再读一遍"
    );
    assert_eq!(
        first_round_offset(Some(ReadOffset::new(500)), t0(), history),
        Some(ReadOffset::new(0)),
        "老记录没有 modified：当窗口内处理"
    );
}

/// R1 的装配面：调度器首轮把自己的 `now` 与 `history` 交给 [`first_round_offset`]，
/// 窗口外文件的偏移原样传到 adapter。
#[tokio::test(start_paused = true)]
async fn first_round_passes_offsets_outside_the_window_through() {
    let stale = ReadOffset::with_stat(500, 500, t0() - TimeDelta::hours(48));
    let store = Arc::new(RecordingStore::new());
    store.inner.save_offset("/log/a.jsonl", stale.clone());
    let fake = Arc::new(
        FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
            .installation(Installation::default())
            .evidence([])
            .offsets([("/log/a.jsonl", stale.clone())])
            .build(),
    );
    let harness = fake_harness(Arc::clone(&fake), Arc::clone(&store));

    harness.scheduler.start().await;

    assert_eq!(
        fake.observed_offsets().get("/log/a.jsonl"),
        Some(&Some(stale)),
        "默认窗口 24 小时，48 小时前的文件不归零"
    );

    harness.scheduler.stop().await;
}

/// 方案 B 第 1 条：偏移存在时，首轮仍然从 0 读（老记录没有 `modified`，按窗口内处理）。
#[tokio::test(start_paused = true)]
async fn first_round_reads_from_zero_even_with_a_stored_offset() {
    let store = Arc::new(RecordingStore::new());
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::new(500));
    let fake = Arc::new(
        FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
            .installation(Installation::default())
            .evidence([])
            .offsets([("/log/a.jsonl", ReadOffset::new(500))])
            .build(),
    );
    let harness = fake_harness(Arc::clone(&fake), Arc::clone(&store));

    harness.scheduler.start().await;

    assert_eq!(
        fake.observed_offsets().get("/log/a.jsonl"),
        Some(&Some(ReadOffset::new(0))),
        "首轮把已读字节数归零，从头全量重读"
    );

    harness.scheduler.stop().await;
}

/// 方案 B 第 2 条：窗口内的文件首轮清零，传下去的 `size` 与 `modified` 与 Store 里存的一致（不是 None）。
#[tokio::test(start_paused = true)]
async fn first_round_keeps_size_and_modified() {
    let store = Arc::new(RecordingStore::new());
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::with_stat(500, 500, t0()));
    let fake = Arc::new(
        FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
            .installation(Installation::default())
            .evidence([])
            .offsets([("/log/a.jsonl", ReadOffset::new(500))])
            .build(),
    );
    let harness = fake_harness(Arc::clone(&fake), Arc::clone(&store));

    harness.scheduler.start().await;

    assert_eq!(
        fake.observed_offsets().get("/log/a.jsonl"),
        Some(&Some(ReadOffset::with_stat(0, 500, t0()))),
        "「文件被重写」的判定靠 size 与 modified，归零了就判不出来"
    );

    harness.scheduler.stop().await;
}

/// 方案 B 第 3 条：文件被重写时，首轮仍然命中重写判定、仍然进 reset_sources。
///
/// 重写判定住在 adapter 里，所以这里的 adapter 真按「存的 size 与现在的 size 不一样
/// 就是被重写了」判一次——`bytes` 归零不影响它，因为它看的是 `size` 与 `modified`。
#[tokio::test(start_paused = true)]
async fn first_round_still_detects_a_rewritten_file() {
    let store = Arc::new(RecordingStore::new());
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::with_stat(500, 500, t0()));
    let agent = TestAgent::builder("claude")
        .ask_paths(["/log/a.jsonl"])
        .on_collect(|agent| async move {
            let stored = agent
                .asked()
                .last()
                .cloned()
                .flatten()
                .expect("上一句刚问过");
            // 现在文件只有 64 字节：比存下来的 size 小，就是被重写了。
            let rewritten = stored.size.is_some_and(|size| size > 64);
            Ok(ActivityBatch {
                evidence: Vec::new(),
                offsets: BTreeMap::from([(
                    "/log/a.jsonl".to_string(),
                    ReadOffset::with_stat(64, 64, t0()),
                )]),
                reset_sources: if rewritten {
                    vec!["/log/a.jsonl".to_string()]
                } else {
                    Vec::new()
                },
            })
        })
        .build();
    let harness = Harness::builder()
        .agents([agent])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    assert!(
        harness
            .store
            .only(&["forgetSource"])
            .contains(&"forgetSource:/log/a.jsonl".to_string()),
        "首轮 bytes 归零，但 size 还在，重写判定照样命中并走撤回"
    );

    harness.stop().await;
}

/// 方案 B 第 4 条：首轮的回合事件被 suppress，第二轮不再 suppress。
///
/// 钉的是「同一个标志管两件事」：既然首轮全量回读会把老会话整段重放一遍，那一轮就
/// 必须 suppress，否则重启会把上次运行早就通知过的回合再通知一遍。
#[tokio::test(start_paused = true)]
async fn the_first_round_both_rereads_and_suppresses() {
    let round = Arc::new(AtomicUsize::new(0));
    let agent = {
        let round = Arc::clone(&round);
        TestAgent::builder("claude")
            .ask_paths(["/log/a.jsonl"])
            .on_collect(move |_| {
                let round = Arc::clone(&round);
                async move {
                    let n = round.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut evidence = turn_evidence("s1", "t1", t0(), true);
                    if n >= 2 {
                        evidence.extend(turn_evidence("s2", "t2", t0(), true));
                    }
                    Ok(ActivityBatch {
                        evidence,
                        offsets: BTreeMap::from([(
                            "/log/a.jsonl".to_string(),
                            ReadOffset::with_stat(120, 120, t0()),
                        )]),
                        ..ActivityBatch::default()
                    })
                }
            })
            .build()
    };
    let store = Arc::new(RecordingStore::new());
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::with_stat(80, 80, t0()));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;
    // 同一轮里：偏移归零（全量回读）且不发事件。
    assert_eq!(agent.asked()[0].as_ref().map(|o| o.bytes), Some(0));
    assert!(harness.emitted().is_empty(), "首轮 suppress");

    harness.refresh().await;
    // 第二轮：偏移是上一轮落下的真值，事件也照发。
    assert_eq!(
        agent.asked()[1],
        Some(ReadOffset::with_stat(120, 120, t0()))
    );
    assert_eq!(harness.emitted().len(), 1);
    assert_eq!(
        harness.emitted()[0].session_id.as_deref(),
        Some("s2"),
        "首轮就见过的 s1 不该在第二轮补发"
    );

    harness.stop().await;
}

/// 方案 B 第 5 条：首轮全量重读后，账本不重复计数（靠 record_usage 的幂等写）。
#[tokio::test(start_paused = true)]
async fn a_full_reread_does_not_double_count() {
    let store = Arc::new(RecordingStore::new());
    // 上一次运行已经把这条响应记进账本了，偏移也落到了 120。
    // 会话 id 与本轮重读出来的那条一致，才真的走到「全同即跳过」那条路径。
    store.inner.record_usage(&[UsageEvent {
        source: "/log/a.jsonl".to_string(),
        key: "m:1".to_string(),
        session_id: Some("s1".to_string()),
        at: t0(),
        vendor: "claude".to_string(),
        model: "sonnet".to_string(),
        input: 100,
        output: 20,
        cache_read: 0,
        cache_write: 0,
    }]);
    store
        .inner
        .save_offset("/log/a.jsonl", ReadOffset::with_stat(120, 120, t0()));
    let before = store.inner.token_buckets(t0() - TimeDelta::hours(1));

    let agent = TestAgent::builder("claude")
        .ask_paths(["/log/a.jsonl"])
        .on_collect(|_| async {
            // 首轮从 0 重读，同一条响应因此又被读到一次。
            let mut evidence = turn_evidence("s1", "t1", t0(), true);
            evidence.push(tokens("s1", t0(), "/log/a.jsonl"));
            Ok(ActivityBatch {
                evidence,
                offsets: BTreeMap::from([(
                    "/log/a.jsonl".to_string(),
                    ReadOffset::with_stat(120, 120, t0()),
                )]),
                ..ActivityBatch::default()
            })
        })
        .build();
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .store(Arc::clone(&store))
        .build();

    harness.start().await;

    assert_eq!(agent.asked()[0].as_ref().map(|o| o.bytes), Some(0));
    assert_eq!(store.inner.usage_events().len(), 1, "同键事件不重复");
    assert_eq!(
        store.inner.token_buckets(t0() - TimeDelta::hours(1)),
        before,
        "桶一个数都没多"
    );

    harness.stop().await;
}

// ------------------------------------------------ 方案 B 用例的小装配帮手

/// 用现成的 [`FakeAgentAdapter`] 装一台调度器：它的 `observed_offsets()` 正是用来验
/// 方案 B 的。
fn fake_harness(adapter: Arc<FakeAgentAdapter>, store: Arc<RecordingStore>) -> Harness {
    let platform = Arc::new(FakePlatform::new());
    let outlet = Arc::new(RecordingOutlet::new("test"));
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
    let registry = Arc::new(AgentRegistry::new(
        vec![adapter as Arc<dyn AgentAdapter>],
        Arc::clone(&platform) as Arc<dyn Platform>,
        BTreeSet::new(),
    ));
    let scheduler = Scheduler::new(SchedulerConfig::new(
        registry,
        Arc::clone(&platform) as Arc<dyn Platform>,
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::clone(&clock),
        vec![Arc::clone(&outlet) as Arc<dyn Outlet>],
        TEST_SECRET,
    ));
    Harness {
        scheduler,
        store,
        platform,
        clock,
        outlet,
    }
}

/// 回拨日结束前，今天零点可能比报告时间早 24.5 小时，仍须保留该用量。
#[tokio::test(start_paused = true)]
async fn report_keeps_usage_beyond_session_history_for_long_calendar_days() {
    let store = Arc::new(RecordingStore::new());
    let at = t0() - TimeDelta::hours(24) - TimeDelta::minutes(30);
    store.inner.record_usage(&[UsageEvent {
        source: "/log/dst.jsonl".into(),
        key: "dst".into(),
        session_id: None,
        at,
        vendor: "codex".into(),
        model: "test".into(),
        input: 123,
        output: 0,
        cache_read: 0,
        cache_write: 0,
    }]);
    let harness = Harness::builder().store(store).build();
    harness.start().await;
    assert_eq!(
        harness
            .report()
            .usage
            .iter()
            .map(|bucket| bucket.input)
            .sum::<u64>(),
        123
    );
    harness.stop().await;
}
