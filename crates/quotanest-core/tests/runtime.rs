//! [`Runtime`] 的用例：启停顺序、幂等、强制刷新、出口启动失败的回滚、
//! 没起来时 refresh / stop 是空操作、「先 publish 上次报告再 start 出口」、
//! 「先停调度器再关出口」。
//!
//! 两条测试基建上的约定：
//!
//! 1. 虚拟时间由 `#[tokio::test(start_paused = true)]` 驱动，不必手写推进轮数。
//! 2. 「定时器全没了」没有直接的观测点（定时器是 `select!` 里随 future 一起丢掉的），
//!    改成断言可观测的后果：停掉之后把虚拟时间推 30 分钟，两条线都不再有任何调用与发布。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::application::{Runtime, RuntimeConfig, retained_quotas_by_vendor};
use quotanest_core::domain::{
    AgentInfo, Installation, QuotaError, QuotaErrorKind, QuotaReading, RawWindow,
};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, AgentAdapter, Clock, OffsetLookup, Outlet, OutletContext,
    OutletStatus, Platform, PortError, PortResult, QuotaCapability, Store,
};
use quotanest_core::testing::fixtures::t0;
use quotanest_core::testing::{FakePlatform, MemoryStore, RecordingOutlet, TokioClock};
use quotanest_protocol::messages::{HudEvent, HudEventKind};
use quotanest_protocol::models::{AccountInfo, QuotaWindow, UsageReport};
use tokio::sync::broadcast;

// ============================================================== 造数据的帮手

/// 归一化账号标识用的密钥，用例之间保持一致。
const TEST_SECRET: &str = "test-secret";

/// 造一个窗口。
fn window(
    id: &str,
    vendor: &str,
    label: &str,
    remaining_pct: f64,
    observed_at: DateTime<Utc>,
) -> QuotaWindow {
    QuotaWindow {
        id: id.to_string(),
        vendor: vendor.to_string(),
        label: label.to_string(),
        remaining_pct,
        observed_at,
        reset_at: None,
        window_duration: None,
        account_key: None,
        model_family: None,
    }
}

/// 上一次运行保留下来的报告：一个剩余 15% 的 5 小时窗口。
fn retained_report() -> UsageReport {
    let observed_at = t0() - TimeDelta::hours(1);
    UsageReport {
        quotas: vec![window(
            "claude:five_hour",
            "claude",
            "5 小时",
            15.0,
            observed_at,
        )],
        ..UsageReport::empty(observed_at)
    }
}

/// 造一次单窗口的额度读数。
fn quota_reading(observed_at: DateTime<Utc>, used_percent: f64) -> QuotaReading {
    QuotaReading {
        windows: vec![RawWindow::new("five_hour", used_percent)],
        ..QuotaReading::new(observed_at)
    }
}

// ================================================================ TestAdapter

/// 一个可配置 Agent 的全部状态与调用计数。
///
/// 不用 `testing::FakeAgentAdapter`：它不记调用次数，
/// 而这一组用例要断言的正是「探测了几次、读了几次」。
struct TestAgent {
    info: AgentInfo,
    /// 给了才有活动能力；批次固定为空，这组用例不关心证据内容。
    has_activity: bool,
    /// 给了才有额度能力；每次 `read()` 原样返回它。
    quota: Option<Result<QuotaReading, QuotaError>>,
    /// 每次 `collect` 先睡这么久，用来把一轮活动卡在半路上。
    collect_delay: TimeDelta,
    first_quota_delay: TimeDelta,
    /// 活动能力声明的、变化时该触发一次采集的目录。
    watched_directories: Vec<String>,
    /// 睡觉也走 [`Clock`] 端口，不直接摸运行时的定时器。虚拟时间从同一个零点起算，
    /// 所以它与运行时用的那个时钟走在一起。
    clock: Arc<dyn Clock>,
    detect_calls: AtomicUsize,
    collect_calls: AtomicUsize,
    read_calls: AtomicUsize,
}

impl TestAgent {
    fn new(
        id: &str,
        has_activity: bool,
        quota: Option<Result<QuotaReading, QuotaError>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            info: AgentInfo::new(id.to_string(), id.to_string()),
            has_activity,
            quota,
            collect_delay: TimeDelta::zero(),
            first_quota_delay: TimeDelta::zero(),
            watched_directories: Vec::new(),
            clock: Arc::new(TokioClock::new(t0())),
            detect_calls: AtomicUsize::new(0),
            collect_calls: AtomicUsize::new(0),
            read_calls: AtomicUsize::new(0),
        })
    }

    /// 只读活动、不报额度。
    fn activity_only(id: &str) -> Arc<Self> {
        Self::new(id, true, None)
    }

    /// 只读活动，而且每轮 `collect` 要花 `delay` 这么久。
    fn slow_activity(id: &str, delay: TimeDelta) -> Arc<Self> {
        Arc::new(Self {
            collect_delay: delay,
            ..Arc::into_inner(Self::new(id, true, None)).expect("刚造出来的 Arc 只有一份")
        })
    }

    /// 只读活动，而且盯着 `directories` 里的目录：这些目录一变就该采集一轮。
    fn watching_activity<S: Into<String>>(
        id: &str,
        directories: impl IntoIterator<Item = S>,
    ) -> Arc<Self> {
        Arc::new(Self {
            watched_directories: directories.into_iter().map(Into::into).collect(),
            ..Arc::into_inner(Self::new(id, true, None)).expect("刚造出来的 Arc 只有一份")
        })
    }

    /// 只报额度、不读活动。
    fn quota_only(id: &str, quota: Result<QuotaReading, QuotaError>) -> Arc<Self> {
        Self::new(id, false, Some(quota))
    }

    fn detect_calls(&self) -> usize {
        self.detect_calls.load(Ordering::Relaxed)
    }

    fn collect_calls(&self) -> usize {
        self.collect_calls.load(Ordering::Relaxed)
    }

    fn read_calls(&self) -> usize {
        self.read_calls.load(Ordering::Relaxed)
    }
}

/// 把一个 [`TestAgent`] 包成 [`AgentAdapter`]。
struct TestAdapter {
    agent: Arc<TestAgent>,
}

impl TestAdapter {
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
        self.agent.detect_calls.fetch_add(1, Ordering::Relaxed);
        Ok(Some(Installation::default()))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        self.agent.quota.as_ref()?;
        Some(Arc::new(TestQuota {
            agent: Arc::clone(&self.agent),
        }))
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if !self.agent.has_activity {
            return None;
        }
        Some(Arc::new(TestActivity {
            watched_directories: self.agent.watched_directories.clone(),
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
        let reads = self.agent.read_calls.fetch_add(1, Ordering::Relaxed);
        if reads == 0 && self.agent.first_quota_delay > TimeDelta::zero() {
            self.agent.clock.sleep(self.agent.first_quota_delay).await;
        }
        self.agent.quota.clone().expect("配了才会有额度能力")
    }
}

struct TestActivity {
    agent: Arc<TestAgent>,
    watched_directories: Vec<String>,
}

#[async_trait]
impl ActivityCapability for TestActivity {
    fn watched_directories(&self) -> &[String] {
        &self.watched_directories
    }

    async fn collect(
        &self,
        _now: DateTime<Utc>,
        _offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        self.agent.collect_calls.fetch_add(1, Ordering::Relaxed);
        if self.agent.collect_delay > TimeDelta::zero() {
            self.agent.clock.sleep(self.agent.collect_delay).await;
        }
        Ok(ActivityBatch::default())
    }
}

// ============================================================== LoggingOutlet

/// 把 `publish` / `start` / `stop` 都写进一份共享日志的出口。
///
/// `publish` 也记，因为「出口还没 start 就先 publish 上次保留的报告」正是要钉的语义之一。
struct LoggingOutlet {
    id: String,
    log: Arc<Mutex<Vec<String>>>,
    /// `true` 时 [`Outlet::start`] 报错，用来触发回滚。
    fail_start: Mutex<bool>,
    /// `true` 时 [`Outlet::start`] 中途让出一次执行权。
    ///
    /// 生产上「起一个出口」本来就要绑端口、握手，一定会挂起；用例要在这个挂起的
    /// 窗口里插进一次 `stop`，所以需要一个确定的让出点。
    yield_on_start: bool,
    /// `true` 时 [`Outlet::stop`] 报错（已经记过一次 stop）。停机路径上这是真会发生的：
    /// 连接早断了、句柄已经无效。
    fail_stop: Mutex<bool>,
    /// [`Outlet::stop`] 要花多久。关一条真连接不是瞬间的事，而「停止顺序」这条规则
    /// 只有在关出口要花时间时才看得出差别。
    stop_delay: TimeDelta,
    /// 睡觉走 [`Clock`] 端口，理由同 [`TestAgent::clock`]。
    clock: Arc<dyn Clock>,
    stopped: AtomicUsize,
    status: broadcast::Sender<OutletStatus>,
}

impl LoggingOutlet {
    fn new(id: &str, log: &Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        Self::slow(id, log, TimeDelta::zero())
    }

    /// 一个关起来要花 `stop_delay` 的出口。
    fn slow(id: &str, log: &Arc<Mutex<Vec<String>>>, stop_delay: TimeDelta) -> Arc<Self> {
        let (status, _) = broadcast::channel(8);
        Arc::new(Self {
            id: id.to_string(),
            log: Arc::clone(log),
            fail_start: Mutex::new(false),
            yield_on_start: false,
            fail_stop: Mutex::new(false),
            stop_delay,
            clock: Arc::new(TokioClock::new(t0())),
            stopped: AtomicUsize::new(0),
            status,
        })
    }

    /// 造一个 [`Outlet::start`] 中途会挂起一次的出口。
    fn yielding(id: &str, log: &Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        Arc::new(Self {
            yield_on_start: true,
            ..Arc::into_inner(Self::new(id, log)).expect("刚造出来的 Arc 只有一份")
        })
    }

    /// 造一个起不来的出口（端口被占是生产上最常见的原因）。
    fn failing(id: &str, log: &Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        let outlet = Self::new(id, log);
        *outlet.fail_start.lock().unwrap() = true;
        outlet
    }

    /// 让它下次能起来。
    fn repair(&self) {
        *self.fail_start.lock().unwrap() = false;
    }

    /// 让它关不掉。
    fn break_stop(&self) {
        *self.fail_stop.lock().unwrap() = true;
    }

    fn stopped(&self) -> usize {
        self.stopped.load(Ordering::Relaxed)
    }
}

#[async_trait]
impl Outlet for LoggingOutlet {
    fn id(&self) -> &str {
        &self.id
    }

    async fn start(&self, _context: OutletContext) -> PortResult<()> {
        self.log.lock().unwrap().push(format!("start:{}", self.id));
        if *self.fail_start.lock().unwrap() {
            return Err(PortError::new("AddressInUse"));
        }
        if self.yield_on_start {
            tokio::task::yield_now().await;
        }
        Ok(())
    }

    fn publish(&self, _report: Arc<UsageReport>) {
        self.log
            .lock()
            .unwrap()
            .push(format!("publish:{}", self.id));
    }

    fn emit(&self, _event: HudEvent) {}

    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.status.subscribe()
    }

    async fn stop(&self) -> PortResult<()> {
        self.stopped.fetch_add(1, Ordering::Relaxed);
        self.log.lock().unwrap().push(format!("stop:{}", self.id));
        if *self.fail_stop.lock().unwrap() {
            return Err(PortError::new("ConnectionClosed"));
        }
        if self.stop_delay > TimeDelta::zero() {
            self.clock.sleep(self.stop_delay).await;
        }
        Ok(())
    }
}

// ==================================================================== Harness

/// 一台装好的运行时加上它周围的假实现。
struct Harness {
    runtime: Runtime,
    platform: Arc<FakePlatform>,
    clock: Arc<dyn Clock>,
}

impl Harness {
    fn builder() -> HarnessBuilder {
        HarnessBuilder {
            agents: Vec::new(),
            outlets: Vec::new(),
            store: None,
            platform: None,
            disabled: BTreeSet::new(),
            outlet_config: BTreeMap::new(),
        }
    }

    /// 起跑并等两条线都跑完一轮。
    ///
    /// [`Runtime::start`] 只等活动首轮（额度线要拉子进程，不该挡启动），
    /// 所以断言额度状态前需要一个确定的会合点，用 `Scheduler::wait_quota_round`。
    /// 它排一个不带强制刷新的信号，不会凭空多读一次额度。
    async fn start(&self) -> PortResult<()> {
        self.runtime.start().await?;
        self.runtime.scheduler().wait_quota_round().await;
        Ok(())
    }

    /// 把虚拟时间往前推；这段时间里到期的定时器会被唤醒并跑完。
    async fn advance(&self, delta: TimeDelta) {
        self.clock.sleep(delta).await;
    }

    /// 停下来并关掉平台还开着的目录监听流。
    async fn stop(&self) {
        self.runtime.stop().await;
        self.platform.close();
    }
}

struct HarnessBuilder {
    agents: Vec<Arc<TestAgent>>,
    outlets: Vec<Arc<dyn Outlet>>,
    store: Option<Arc<MemoryStore>>,
    platform: Option<Arc<FakePlatform>>,
    disabled: BTreeSet<String>,
    outlet_config: BTreeMap<String, BTreeMap<String, String>>,
}

impl HarnessBuilder {
    fn agents(mut self, agents: impl IntoIterator<Item = Arc<TestAgent>>) -> Self {
        self.agents = agents.into_iter().collect();
        self
    }

    fn outlets(mut self, outlets: impl IntoIterator<Item = Arc<dyn Outlet>>) -> Self {
        self.outlets = outlets.into_iter().collect();
        self
    }

    fn store(mut self, store: Arc<MemoryStore>) -> Self {
        self.store = Some(store);
        self
    }

    /// 给一台预先声明了目录的平台；不给就用空的那台。
    fn platform(mut self, platform: Arc<FakePlatform>) -> Self {
        self.platform = Some(platform);
        self
    }

    fn disabled<S: Into<String>>(mut self, disabled: impl IntoIterator<Item = S>) -> Self {
        self.disabled = disabled.into_iter().map(Into::into).collect();
        self
    }

    fn outlet_config<S: Into<String>>(
        mut self,
        outlet_id: S,
        config: impl IntoIterator<Item = (&'static str, &'static str)>,
    ) -> Self {
        self.outlet_config.insert(
            outlet_id.into(),
            config
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        self
    }

    fn build(self) -> Harness {
        let store = self.store.unwrap_or_else(|| Arc::new(MemoryStore::new()));
        let platform = self
            .platform
            .unwrap_or_else(|| Arc::new(FakePlatform::new()));
        let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(t0()));
        let adapters: Vec<Arc<dyn AgentAdapter>> =
            self.agents.iter().map(TestAdapter::wrap).collect();
        let config = RuntimeConfig {
            disabled_agents: self.disabled,
            outlet_config: self.outlet_config,
            ..RuntimeConfig::new("server-1", "测试机", "pair-token", TEST_SECRET)
        };
        let runtime = Runtime::new(
            config,
            Arc::clone(&platform) as Arc<dyn Platform>,
            Arc::clone(&store) as Arc<dyn Store>,
            Arc::clone(&clock),
            adapters,
            self.outlets,
        );
        Harness {
            runtime,
            platform,
            clock,
        }
    }
}

// ======================================================== 用例：Runtime.start

/// 先把上次保留的报告原样发出去，客户端连上来立刻有东西看。
#[tokio::test(start_paused = true)]
async fn start_publishes_the_retained_report_first() {
    let store = Arc::new(MemoryStore::new());
    let retained = retained_report();
    store.retain(&retained);
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([TestAgent::activity_only("claude")])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .store(store)
        .build();

    harness.start().await.expect("出口都能起来");

    let published = outlet.published();
    // 发出去的是 `Arc` 句柄：这里验「内容与保留的那份一字不差」，
    // 「同一个句柄发给每个出口」由下面那条验。
    assert_eq!(*published[0], retained);
    assert!(
        published.len() > 1,
        "之后还有本次采集的报告，实际只有 {} 份",
        published.len()
    );

    harness.stop().await;
}

/// 这张卡的语义要点一：出口还没 start 就先 publish，是刻意的。
///
/// `publish` 是发送即忘，出口自己持有「最近一份报告」，等它 start 之后补发给新连上的
/// 客户端。反过来写（先 start 再 publish）表面上也能跑，但会把这条约定悄悄改掉。
#[tokio::test(start_paused = true)]
async fn retained_report_is_published_before_outlets_start() {
    let store = Arc::new(MemoryStore::new());
    store.retain(&retained_report());
    let log = Arc::new(Mutex::new(Vec::new()));
    let outlet = LoggingOutlet::new("lan", &log);
    let harness = Harness::builder()
        .agents([TestAgent::activity_only("claude")])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .store(store)
        .build();

    harness.start().await.expect("出口都能起来");
    harness.stop().await;

    let log = log.lock().unwrap().clone();
    assert_eq!(log[0], "publish:lan");
    assert_eq!(log[1], "start:lan");
}

/// 重启不把已经报过的阈值再报一遍——防重靠持久化的已宣布集合，不靠回填的窗口
/// （`quota_alerts` 只看本次读数，回填的窗口只用于展示与已宣布键的裁剪）。
#[tokio::test(start_paused = true)]
async fn announced_keys_survive_a_restart_and_suppress_the_repeat() {
    let store = Arc::new(MemoryStore::new());
    store.retain(&retained_report());
    // 上一次运行真正报过 20% 阈值时就会落这把键；重启后靠它去重，不靠回填的窗口。
    store.mark_announced("quota:claude:five_hour:20:none");
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([TestAgent::quota_only(
            "claude",
            Ok(quota_reading(t0(), 85.0)),
        )])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .store(store)
        .build();

    harness.start().await.expect("出口都能起来");

    let published = outlet.published();
    let last = published.last().expect("至少发布过一份报告");
    assert_eq!(last.quotas.len(), 1);
    assert_eq!(last.quotas[0].remaining_pct, 15.0);
    assert!(
        outlet.emitted().is_empty(),
        "剩余 15% 处于阈值以下但已宣布过，不该重发，实际发了 {:?}",
        outlet.emitted()
    );

    harness.stop().await;
}

/// 对照——没有上次的报告时，同样的读数会发一条告警。
///
/// 与上一条成对：两条用例唯一的差别是 Store 里有没有预先写入的已宣布键；这里
/// 没有，所以同样剩余 15% 的读数会照常发一次。
#[tokio::test(start_paused = true)]
async fn without_a_retained_report_the_same_reading_alerts() {
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([TestAgent::quota_only(
            "claude",
            Ok(quota_reading(t0(), 85.0)),
        )])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();

    harness.start().await.expect("出口都能起来");

    let emitted = outlet.emitted();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].kind, HudEventKind::QuotaLow);

    harness.stop().await;
}

/// 回填的窗口也是报告里的「上次成功值」，这次读失败仍然显示它。
#[tokio::test(start_paused = true)]
async fn seeded_windows_survive_a_failed_read() {
    let store = Arc::new(MemoryStore::new());
    store.retain(&retained_report());
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([TestAgent::quota_only(
            "claude",
            Err(QuotaError::new(QuotaErrorKind::Timeout)),
        )])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .store(store)
        .build();

    harness.start().await.expect("出口都能起来");

    let published = outlet.published();
    let report = published.last().expect("至少发布过一份报告");
    assert_eq!(report.quotas.len(), 1);
    assert_eq!(report.quotas[0].remaining_pct, 15.0);
    assert_eq!(report.quotas[0].observed_at, t0() - TimeDelta::hours(1));
    assert_eq!(report.notices["claude"], "额度读取超时");

    harness.stop().await;
}

/// 出口按给定顺序启动，停止时反序，每个都收到 stop。
#[tokio::test(start_paused = true)]
async fn outlets_start_in_order_and_stop_in_reverse() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let first = LoggingOutlet::new("lan", &log);
    let second = LoggingOutlet::new("relay", &log);
    // 先关的那个关不掉：停机时「一个出口关不掉」不该拦住剩下的
    // （见 runtime.rs 模块文档第 3 条）。
    second.break_stop();
    let harness = Harness::builder()
        .agents([TestAgent::activity_only("claude")])
        .outlets([
            Arc::clone(&first) as Arc<dyn Outlet>,
            Arc::clone(&second) as Arc<dyn Outlet>,
        ])
        .build();

    harness.start().await.expect("出口都能起来");
    harness.stop().await;

    // 没有保留报告，所以日志里只剩启停；`publish` 由调度器在各轮之后发，这里滤掉。
    let log: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|line| !line.starts_with("publish:"))
        .cloned()
        .collect();
    assert_eq!(log, ["start:lan", "start:relay", "stop:relay", "stop:lan"]);
    assert_eq!(first.stopped(), 1);
    assert_eq!(second.stopped(), 1);
}

/// 这张卡的语义要点三：某个出口起不来就整体起不来，已经起来的按相反顺序收回去。
///
/// 不回滚的话守护进程会带着半套出口停在那儿——端口占着，调度器却没跑。
#[tokio::test(start_paused = true)]
async fn a_failing_outlet_rolls_back_the_started_ones() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let lan = LoggingOutlet::new("lan", &log);
    let relay = LoggingOutlet::new("relay", &log);
    // 回滚时先关 relay，让它关不掉：回滚要把**每个**已起来的出口都试一遍，
    // 不是遇到第一个关不掉的就停手，否则 lan 的端口就漏在那儿了。
    relay.break_stop();
    let broken = LoggingOutlet::failing("broken", &log);
    let agent = TestAgent::activity_only("claude");
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([
            Arc::clone(&lan) as Arc<dyn Outlet>,
            Arc::clone(&relay) as Arc<dyn Outlet>,
            Arc::clone(&broken) as Arc<dyn Outlet>,
        ])
        .build();

    let error = harness
        .runtime
        .start()
        .await
        .expect_err("第三个出口起不来，整体就起不来");

    assert_eq!(error, PortError::new("AddressInUse"));
    assert_eq!(
        log.lock().unwrap().clone(),
        [
            "start:lan",
            "start:relay",
            "start:broken",
            "stop:relay",
            "stop:lan"
        ],
        "回滚要按相反顺序，而且不该去 stop 那个根本没起来的出口"
    );
    // 调度器没起跑：推 30 分钟也不会有人去采集。
    harness.advance(TimeDelta::minutes(30)).await;
    assert_eq!(agent.collect_calls(), 0);

    // 起不来之后运行时仍然是「没起来」的状态，修好就能再起一次。
    broken.repair();
    harness.start().await.expect("修好之后起得来");
    assert_eq!(agent.collect_calls(), 1);

    harness.stop().await;
}

/// 每个出口拿到自己的那份配置与配对信息。
#[tokio::test(start_paused = true)]
async fn each_outlet_gets_its_own_config() {
    let lan = Arc::new(RecordingOutlet::new("lan"));
    let relay = Arc::new(RecordingOutlet::new("relay"));
    let harness = Harness::builder()
        .outlets([
            Arc::clone(&lan) as Arc<dyn Outlet>,
            Arc::clone(&relay) as Arc<dyn Outlet>,
        ])
        .outlet_config("relay", [("endpoint", "wss://relay.example")])
        .build();

    harness.start().await.expect("出口都能起来");

    let started = lan.started();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].server_id, "server-1");
    assert_eq!(started[0].server_name, "测试机");
    assert_eq!(started[0].token, "pair-token");
    assert!(started[0].config.is_empty());
    let relay_started = relay.started();
    assert_eq!(relay_started.len(), 1);
    assert_eq!(
        relay_started[0].config,
        BTreeMap::from([("endpoint".to_string(), "wss://relay.example".to_string())])
    );

    harness.stop().await;
}

/// 被禁用的 Agent 既不探测也不进报告。
#[tokio::test(start_paused = true)]
async fn disabled_agents_are_neither_detected_nor_reported() {
    let agent = TestAgent::quota_only("codex", Ok(quota_reading(t0(), 10.0)));
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .disabled(["codex"])
        .build();

    harness.start().await.expect("出口都能起来");

    assert_eq!(agent.detect_calls(), 0);
    assert_eq!(agent.read_calls(), 0);
    let published = outlet.published();
    assert!(
        published
            .last()
            .expect("至少发布过一份报告")
            .notices
            .is_empty()
    );

    harness.stop().await;
}

/// 运行中动态停用与恢复来源：停用立即移出调度器与报告，恢复立即重新探测并采集。
#[tokio::test(start_paused = true)]
async fn set_disabled_agents_toggles_collection_and_updates_catalog() {
    let agent = TestAgent::quota_only("pi", Ok(quota_reading(t0(), 15.0)));
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();

    harness.start().await.expect("出口都能起来");
    let catalog = harness.runtime.catalog();
    assert_eq!(catalog.len(), 1);
    assert!(catalog[0].detected);
    assert!(catalog[0].enabled);
    assert!(catalog[0].has_quota);

    harness
        .runtime
        .set_disabled_agents(["pi".to_string()].into_iter().collect())
        .await;
    let disabled_catalog = harness.runtime.catalog();
    assert!(!disabled_catalog[0].enabled);
    assert!(!disabled_catalog[0].detected);
    assert!(
        outlet
            .published()
            .last()
            .expect("停用后应立即重发报告")
            .quotas
            .is_empty()
    );

    harness
        .runtime
        .set_disabled_agents(std::collections::BTreeSet::new())
        .await;
    let restored = harness.runtime.catalog();
    assert!(restored[0].enabled);
    assert!(restored[0].detected);
    assert!(agent.read_calls() >= 2);

    harness.stop().await;
}

/// 重复 start 不会起第二套定时器。
///
/// 「有没有第二套定时器」没有直接观测点，所以数可观测的后果：
/// 第二次 `start()` 不再探测、不再采集、不再发报告。
#[tokio::test(start_paused = true)]
async fn starting_twice_does_not_start_a_second_set_of_timers() {
    let agent = TestAgent::activity_only("claude");
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();

    harness.start().await.expect("出口都能起来");
    let detects = agent.detect_calls();
    let collects = agent.collect_calls();
    let published = outlet.published().len();
    let started = outlet.started().len();

    harness.runtime.start().await.expect("第二次是空操作");

    assert_eq!(agent.detect_calls(), detects);
    assert_eq!(agent.collect_calls(), collects);
    assert_eq!(outlet.published().len(), published);
    assert_eq!(outlet.started().len(), started, "出口也不该被 start 第二遍");

    harness.stop().await;
}

// =============================================== 用例：Runtime.refresh / stop

/// refresh 让活动线与额度线各跑一轮，不受最小间隔约束。
#[tokio::test(start_paused = true)]
async fn refresh_runs_both_lines_once() {
    let agent = TestAgent::new("claude", true, Some(Ok(quota_reading(t0(), 10.0))));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::new(RecordingOutlet::new("lan")) as Arc<dyn Outlet>])
        .build();
    harness.start().await.expect("出口都能起来");
    assert_eq!(agent.collect_calls(), 1);
    assert_eq!(agent.read_calls(), 1);

    harness.runtime.refresh().await;

    assert_eq!(agent.collect_calls(), 2);
    assert_eq!(agent.read_calls(), 2);

    harness.stop().await;
}

#[tokio::test(start_paused = true)]
async fn quota_toggle_cancels_in_flight_read_and_discards_queued_vendors() {
    let slow = Arc::new(TestAgent {
        first_quota_delay: TimeDelta::minutes(5),
        ..Arc::into_inner(TestAgent::quota_only(
            "claude",
            Ok(quota_reading(t0(), 99.0)),
        ))
        .unwrap_or_else(|| unreachable!())
    });
    let codex = TestAgent::quota_only("codex", Ok(quota_reading(t0(), 30.0)));
    let agy = TestAgent::quota_only("antigravity", Ok(quota_reading(t0(), 10.0)));
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([slow.clone(), codex.clone(), agy.clone()])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();

    harness.runtime.start().await.unwrap();
    // 第一家挂起，另外两家已经被选中，等待本轮轮到自己。
    harness.advance(TimeDelta::milliseconds(1)).await;
    assert_eq!(
        [slow.read_calls(), codex.read_calls(), agy.read_calls()],
        [1, 0, 0]
    );
    let previous_reports = outlet.published().len();
    harness.runtime.set_quota_fetch_enabled(false);
    harness.runtime.scheduler().wait_quota_round().await;
    assert_eq!(
        [slow.read_calls(), codex.read_calls(), agy.read_calls()],
        [1, 0, 0]
    );
    assert!(
        outlet.published()[previous_reports..]
            .iter()
            .all(|r| r.quotas.is_empty() && r.notices.is_empty())
    );
    assert!(outlet.emitted().is_empty());

    harness.runtime.set_quota_fetch_enabled(true);
    harness.advance(TimeDelta::milliseconds(1)).await;
    assert_eq!(
        [slow.read_calls(), codex.read_calls(), agy.read_calls()],
        [2, 1, 1]
    );
    assert_eq!(outlet.published().last().unwrap().quotas.len(), 3);
    harness.stop().await;
}

/// stop 之后定时器全部取消，两条线都不再跑。
#[tokio::test(start_paused = true)]
async fn stop_cancels_everything() {
    let agent = TestAgent::new("claude", true, Some(Ok(quota_reading(t0(), 10.0))));
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();
    harness.start().await.expect("出口都能起来");

    harness.stop().await;
    assert_eq!(outlet.stopped(), 1);

    let collects = agent.collect_calls();
    let reads = agent.read_calls();
    let published = outlet.published().len();
    harness.advance(TimeDelta::minutes(30)).await;

    assert_eq!(agent.collect_calls(), collects);
    assert_eq!(agent.read_calls(), reads);
    assert_eq!(outlet.published().len(), published);
}

/// 这张卡的语义要点四的前半条：停止时先停调度器（连同它的全部定时器），再关出口。
///
/// 反过来写（先关出口再停调度器）在安静的系统上看不出差别，所以这里造一轮在途的活动：
/// 关出口要花 10 秒，这 10 秒里那一轮会跑完——调度器要是还没停，它就会往一个已经关掉的
/// 出口 publish。
#[tokio::test(start_paused = true)]
async fn stop_stops_the_scheduler_before_the_outlets() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let outlet = LoggingOutlet::slow("lan", &log, TimeDelta::seconds(10));
    let agent = TestAgent::slow_activity("claude", TimeDelta::seconds(5));
    let harness = Arc::new(
        Harness::builder()
            .agents([Arc::clone(&agent)])
            .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
            .build(),
    );

    harness.runtime.start().await.expect("出口都能起来");
    // 再催一轮并让它卡在 collect 里。`refresh` 要等这一轮跑完，所以放到另一个任务上。
    let refreshing = {
        let harness = Arc::clone(&harness);
        tokio::spawn(async move { harness.runtime.refresh().await })
    };
    harness.advance(TimeDelta::seconds(1)).await;
    assert_eq!(agent.collect_calls(), 2, "第二轮该已经开跑了");

    harness.runtime.stop().await;
    let _ = refreshing.await;

    let log = log.lock().unwrap().clone();
    let stopped_at = log
        .iter()
        .position(|line| line == "stop:lan")
        .expect("出口关过");
    assert!(
        !log[stopped_at..]
            .iter()
            .any(|line| line.starts_with("publish:")),
        "关掉的出口不该再收到报告，实际日志：{log:?}"
    );

    harness.platform.close();
}

/// 没起来的时候 refresh 与 stop 都是空操作。
///
/// `Runtime` 被 server 包按 `Arc` 共享，控制通道上先收到 refresh、再收到 start
/// 是条真路径，不该在这里 panic 或半跑一轮。
#[tokio::test(start_paused = true)]
async fn refresh_and_stop_before_start_do_nothing() {
    let agent = TestAgent::new("claude", true, Some(Ok(quota_reading(t0(), 10.0))));
    let outlet = Arc::new(RecordingOutlet::new("lan"));
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .build();

    harness.runtime.refresh().await;
    harness.runtime.stop().await;

    assert_eq!(agent.detect_calls(), 0);
    assert_eq!(agent.collect_calls(), 0);
    assert_eq!(outlet.stopped(), 0, "没起来的出口不该被 stop");
    assert!(outlet.published().is_empty());

    // 这之后照样起得来：stop 没有把 started 标志弄脏。
    harness.start().await.expect("出口都能起来");
    assert_eq!(agent.collect_calls(), 1);
    harness.stop().await;
}

// ============================================ 用例：retained_quotas_by_vendor

fn retained_account(vendor: &str, key: &str) -> AccountInfo {
    AccountInfo {
        vendor: vendor.to_string(),
        key: key.to_string(),
        plan: None,
        email: None,
        observed_at: t0(),
        is_current: true,
    }
}

/// 按厂商分组，组内顺序不变。
#[test]
fn retained_quotas_by_vendor_groups_and_keeps_order() {
    let report = UsageReport {
        quotas: vec![
            window("claude:five_hour", "claude", "5h", 50.0, t0()),
            window("codex:weekly", "codex", "周", 80.0, t0()),
            window("claude:seven_day", "claude", "7d", 30.0, t0()),
        ],
        ..UsageReport::empty(t0())
    };

    let grouped = retained_quotas_by_vendor(&report);

    assert_eq!(
        grouped.keys().cloned().collect::<BTreeSet<_>>(),
        BTreeSet::from(["claude".to_string(), "codex".to_string()])
    );
    assert_eq!(
        grouped["claude"]
            .windows
            .iter()
            .map(|window| window.id.as_str())
            .collect::<Vec<_>>(),
        ["claude:five_hour", "claude:seven_day"]
    );
    assert_eq!(grouped["codex"].windows.len(), 1);
}

/// **窗口与它的账号一起取**：回填只搬走窗口，报告就会进入「窗口带账号标识、
/// 账号列表为空」这种本不该存在的状态，展示层会把这些合法读数当成别人的删掉。
/// 这是 docs/12 记的那次事故，这条用例守住它的前提。
#[test]
fn retained_quotas_by_vendor_keeps_each_account_with_its_windows() {
    let report = UsageReport {
        quotas: vec![
            window("claude:five_hour", "claude", "5h", 50.0, t0()),
            window("codex:weekly", "codex", "周", 80.0, t0()),
        ],
        accounts: vec![
            retained_account("claude", "claude-key"),
            retained_account("codex", "codex-key"),
        ],
        ..UsageReport::empty(t0())
    };

    let grouped = retained_quotas_by_vendor(&report);

    assert_eq!(
        grouped["claude"].account.as_ref().map(|a| a.key.as_str()),
        Some("claude-key")
    );
    assert_eq!(
        grouped["codex"].account.as_ref().map(|a| a.key.as_str()),
        Some("codex-key")
    );
}

/// 报告里有账号却没有窗口的厂商也占一格：回填后它的账号不会停在上一轮的值上。
#[test]
fn retained_quotas_by_vendor_covers_accounts_without_windows() {
    let report = UsageReport {
        accounts: vec![retained_account("claude", "claude-key")],
        ..UsageReport::empty(t0())
    };

    let grouped = retained_quotas_by_vendor(&report);

    assert_eq!(grouped.len(), 1);
    assert!(grouped["claude"].windows.is_empty());
    assert_eq!(
        grouped["claude"].account.as_ref().map(|a| a.key.as_str()),
        Some("claude-key")
    );
}

/// 没有窗口也没有账号时是空表。
#[test]
fn retained_quotas_by_vendor_of_an_empty_report_is_empty() {
    assert!(retained_quotas_by_vendor(&UsageReport::empty(t0())).is_empty());
}

// ============================== 用例：启停互斥

/// 起跑途中收到的 stop 不许被吞掉。
///
/// 控制面是并发的：`start` 挂在某个出口的 `start()` 上时，`started` 还没置真，
/// `stop` 若不排在同一把锁后面，就会看到「没起来」直接返回，而 `start` 回来照样把
/// 调度器起起来——停不掉了。
#[tokio::test(start_paused = true)]
async fn stop_during_start_leaves_the_runtime_stopped() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let agent = TestAgent::watching_activity("claude", ["/watch"]);
    let outlet = LoggingOutlet::yielding("lan", &log);
    let platform = Arc::new(FakePlatform::builder().directories(["/watch"]).build());
    let harness = Harness::builder()
        .agents([Arc::clone(&agent)])
        .outlets([Arc::clone(&outlet) as Arc<dyn Outlet>])
        .platform(platform)
        .build();

    // `start` 会在出口的 `start()` 里让出一次执行权，`stop` 正好插进那个窗口。
    let (started, ()) = tokio::join!(harness.runtime.start(), harness.runtime.stop());
    started.expect("出口都能起来");

    assert!(!harness.runtime.status().started, "停止请求不该被吞掉");
    assert_eq!(outlet.stopped(), 1, "出口该关掉");
    let collects = agent.collect_calls();

    harness.platform.emit_change("/watch/a.jsonl");
    harness.advance(TimeDelta::minutes(30)).await;

    assert_eq!(agent.collect_calls(), collects, "停了就不该再采集");

    harness.platform.close();
}

// ====================================================== 用例：Runtime.status

/// 快照按注册表顺序列 Agent，禁用的不出现，探测到的 `detected` 为真，
/// 阈值与额度线判定用的是同一份。
#[tokio::test(start_paused = true)]
async fn status_lists_enabled_agents_in_registry_order() {
    let claude = TestAgent::activity_only("claude");
    let codex = TestAgent::quota_only("codex", Ok(quota_reading(t0(), 10.0)));
    let disabled = TestAgent::activity_only("gemini");
    let harness = Harness::builder()
        .agents([
            Arc::clone(&claude),
            Arc::clone(&codex),
            Arc::clone(&disabled),
        ])
        .outlets([Arc::new(RecordingOutlet::new("lan")) as Arc<dyn Outlet>])
        .disabled(["gemini"])
        .build();

    // 还没起来：两个都在名单里，但一个都没探测到。
    let before = harness.runtime.status();
    assert!(!before.started);
    assert_eq!(
        before
            .agents
            .iter()
            .map(|agent| agent.vendor.as_str())
            .collect::<Vec<_>>(),
        ["claude", "codex"],
        "顺序跟着注册表，禁用的 gemini 不出现"
    );
    assert!(before.agents.iter().all(|agent| !agent.detected));

    harness.start().await.expect("出口都能起来");

    let status = harness.runtime.status();
    assert!(status.started);
    assert_eq!(status.agents.len(), 2);
    assert_eq!(status.agents[0].vendor, "claude");
    assert_eq!(status.agents[0].display_name, "claude");
    assert!(status.agents[0].detected);
    assert_eq!(status.agents[1].vendor, "codex");
    assert!(status.agents[1].detected);
    assert_eq!(status.quota_thresholds, [20.0, 0.0]);

    harness.runtime.set_warning_quota_percent(35);
    assert_eq!(harness.runtime.status().quota_thresholds, [35.0, 0.0]);

    harness.stop().await;
}
