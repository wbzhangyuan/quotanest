//! Scheduler：两条线（活动、额度）各自串行、互不阻塞，跑完一轮就重新组装报告。
//!
//! 规则见 docs/05-server-architecture.md「实现顺序」第 4 步：
//!
//! * **活动线**的信号是目录变化（2 秒去抖）、兜底定时器、强制刷新与启动首轮。
//!   一轮里按 Agent 顺序串行 `collect_stream`，每个完整文件按固定顺序提交：
//!   `forget_source` → 喂状态机 → `record_usage` → `save_offset`。后续文件失败时
//!   已交付文件保留，未交付游标不动，别的 Agent 照跑；完整首轮结束前持续抑制旧回合。
//! * **额度线**按每个 [`ReadCadence`] 定时，全局串行——同一时刻绝不拉两个引擎。
//!   成功走归一化、采样与告警；失败保留上次成功的窗口与账号，只记 `quota_error`
//!   并让连续失败次数加一，下次读取因此退避。
//! * 任一条线跑完一轮都重新组装报告，走事件去重、落库、发布。
//!
//! 时间与全部定时器一律走 [`Clock`] 端口：本文件不取当前系统时间，也不直接用
//! 运行时的定时器，测试才能用虚拟时间跑完整条循环。
//!
//! # 并发结构（契约第四节写死）
//!
//! 两条线是两个 tokio 任务，在多线程运行时下真能同时动同一份状态，
//! 所以并发结构必须显式写出来：
//!
//! * 状态集中在一个 [`SchedulerState`]，用 **`std::sync::Mutex`** 包着，不用
//!   `tokio::sync::Mutex`。这是刻意的：标准库的锁不能跨 `await` 持有，编译器会逼你
//!   在 await 前放锁，于是「锁不跨 await」从自觉变成可执行的规则。
//! * 两条线是两个 tokio 任务，每一步的形状固定：
//!   **锁 → 取出这一步要的东西（克隆 `Arc` 句柄）→ 放锁 → await IO → 锁 → 提交**。
//! * 每个 Agent 的状态带一个创建时分配的 [`AgentState::id`]：await 回来后重新按
//!   vendor 取一次，id 对不上就说明这个 Agent 在 await 期间被重新探测换掉了，
//!   丢掉的那台状态机不该再收证据。
//! * 调度器状态带一个 [`Scheduler::stop`] 时自增的世代号：每轮开头记下，await 回来后
//!   每次提交前比一次，对不上就说明中途停过机（可能又起来了），旧轮什么都不许再提交。

use std::collections::{BTreeMap, BTreeSet, HashSet, btree_map::Entry};
use std::future::poll_fn;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Poll;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_protocol::messages::HudEvent;
use quotanest_protocol::models::{AccountInfo, QuotaWindow, UsageReport};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::domain::{
    AgentSlice, DEFAULT_QUOTA_THRESHOLDS, QuotaError, QuotaErrorKind, ReadCadence,
    TurnEventOutcome, TurnStateMachine, UsageEvent, agent_activity_of, assemble_report,
    keep_announced, normalize_quota, quota_alerts, quota_announced_keys_for_window, turn_events,
};
use crate::ports::{
    ActivityBatch, ActivityCapability, Clock, Outlet, Platform, QuotaCapability, ReadOffset, Store,
};

use super::registry::AgentRegistry;

/// 额度告警的阈值表：剩余 20% 与 0% 各提醒一次。
///
/// 显式传给 [`quota_alerts`]，好让「算已宣布键」与「算该保留哪些键」用的是同一份
/// 阈值；两处若各写各的，`prune_announced` 会把还该留着的键裁掉。
pub const QUOTA_THRESHOLDS: [f64; 2] = DEFAULT_QUOTA_THRESHOLDS;

/// 本机来源和账号的低额度覆盖规则；None 表示只保留用尽告警。
pub type QuotaWarningRules = BTreeMap<(String, Option<String>), Option<u8>>;

/// 本机来源和账号的固定额度获取间隔，单位为秒；缺省沿用活跃状态周期。
pub type QuotaFetchRules = BTreeMap<(String, Option<String>), u32>;

/// 两条线的信号通道容量。信号只表达「该跑一轮了」，不计数，所以不需要大。
const SIGNAL_CAPACITY: usize = 64;

/// 目录变化汇流通道的容量。满了就丢：调用方只把每条消息当作「有变化」的信号，
/// 去抖是活动线的责任。
const CHANGE_CAPACITY: usize = 64;

/// 给每个 [`AgentState`] 发 id 的计数器，全进程共用一个序列。
static NEXT_AGENT_ID: AtomicU64 = AtomicU64::new(1);

/// 一条线收到的信号：可选地带一个「这一轮跑完了叫我」的回执。
///
/// 回执是 [`Scheduler::start`] / [`Scheduler::refresh`] 用来等一轮跑完的；
/// 定时器与目录变化催的那些不带回执。
type Signal = Option<oneshot::Sender<()>>;

/// 偏移回调的自持有版本。
///
/// 端口的 [`crate::ports::OffsetLookup`] 是个借用，而这个回调要跟着 `collect`
/// 一起被 `tokio::spawn` 出去（adapter panic 才能收敛在它自己那一轮），所以这里
/// 先装进 `Arc`，调用时再借出去。
type OwnedOffsetLookup = Arc<dyn Fn(&str) -> Option<ReadOffset> + Send + Sync>;

/// 这一轮到期的一个 Agent：到期时刻、Agent 顺序、厂商 id、状态 id、额度能力。
///
/// 排序用前两项：最早到期的先读，同刻按 Agent 顺序，结果可复现。
type DueRead = (DateTime<Utc>, usize, String, u64, Arc<dyn QuotaCapability>);

// ======================================================================= 方案 B

/// 方案 B：启动后的第一轮活动把会话窗口内文件的已读字节清零，从头重读，用证据重建状态机。
///
/// 存的 `modified` 不早于 `now - history`（与 `prune` 同一条边界），或没记（老记录），
/// 才清零；窗口外的文件原样续读——它们的会话本来就会被 `prune` 裁掉，从头重读只是把
/// 全部历史再读一遍。
///
/// `size` 与 `modified` **原样保留**——「文件被重写」的判定（变小、等长但 mtime 变了、
/// 比偏移还短）靠它们，归零了就判不出来，撤回会漏。
///
/// 写成具名函数不是风格问题，是给方案 A 留的那道门（契约第五节）：A 落地时就是在这个
/// 函数前面加一句「有会话快照且版本匹配则原样返回 `stored`」，改动收在这一处。
/// 见 docs/05-server-architecture.md 的「已裁定：重启后会话列表几乎空掉」与
/// docs/20-full-collection.md「采集」的 R1。
pub fn first_round_offset(
    stored: Option<ReadOffset>,
    now: DateTime<Utc>,
    history: TimeDelta,
) -> Option<ReadOffset> {
    stored.map(|offset| {
        if offset
            .modified
            .is_none_or(|modified| modified >= now - history)
        {
            ReadOffset { bytes: 0, ..offset }
        } else {
            offset
        }
    })
}

// ================================================================== 配置与装配

/// [`Scheduler`] 的构造参数。
///
/// 前六项必填；后四项有生产默认值，覆盖它们主要是为了测试。
pub struct SchedulerConfig {
    /// 探测 Agent 的注册表；它同时提供 adapter 顺序。
    pub registry: Arc<AgentRegistry>,

    /// 平台端口，活动线用它订阅目录变化。
    ///
    /// [`AgentRegistry`] 没有把平台再借出来的访问器，所以调度器自己收一份句柄。
    /// **装配方传的必须是同一个平台**，否则监听的目录和探测用的不是一套。
    pub platform: Arc<dyn Platform>,

    /// 偏移、账本、采样、已宣布集合与上次报告都落在这里。
    pub store: Arc<dyn Store>,

    /// 当前时间与全部定时器的唯一来源。
    pub clock: Arc<dyn Clock>,

    /// 报告与事件要发往的每个出口。
    pub outlets: Vec<Arc<dyn Outlet>>,

    /// 归一化账号标识用的服务端密钥，必须跨重启稳定。
    pub secret: String,

    /// 会话与报告的窗口：首轮清零哪些偏移、裁会话、取 token 桶都用它。
    /// 采集读哪些文件不看它，账本收全部历史。
    pub history: TimeDelta,

    /// 额度读取的节奏策略。
    pub cadence: ReadCadence,

    /// 目录变化的去抖窗口：最后一次变化之后这么久才读一轮。
    pub watch_debounce: TimeDelta,

    /// 活动线的兜底周期：没有任何目录变化时也要定期读一轮。
    pub activity_sweep: TimeDelta,
}

impl SchedulerConfig {
    /// 六项必填参数加四个生产默认值：保留期 24 小时、默认节奏、去抖 2 秒、兜底 60 秒。
    pub fn new(
        registry: Arc<AgentRegistry>,
        platform: Arc<dyn Platform>,
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        outlets: Vec<Arc<dyn Outlet>>,
        secret: impl Into<String>,
    ) -> Self {
        Self {
            registry,
            platform,
            store,
            clock,
            outlets,
            secret: secret.into(),
            history: TimeDelta::hours(24),
            cadence: ReadCadence::new(),
            watch_debounce: TimeDelta::seconds(2),
            activity_sweep: TimeDelta::seconds(60),
        }
    }
}

// ============================================================ 单个 Agent 的状态

/// 上次报告里某厂商的额度现场：窗口与它们所属的账号。
///
/// **这两样是一个事实，不许分开搬运。** 一次额度读数同时产出「这些窗口」和
/// 「它们属于哪个账号」，窗口里的 `account_key` 只有配上账号才有意义。只回填窗口、
/// 不回填账号，报告就会进入「窗口带账号标识、账号列表为空」这种本不该存在的状态，
/// 消费方只能替它猜一个行为——猜显示猜不显示都是补丁。历史事故见 docs/12。
///
/// 合成一个类型是为了让这种拆分在类型上就写不出来，而不是靠调用方自觉。
#[derive(Debug, Clone, PartialEq)]
pub struct RetainedQuota {
    /// 该厂商上次成功读到的窗口，顺序保持报告里的原样。
    pub windows: Vec<QuotaWindow>,

    /// 这些窗口所属的账号；上次也没读到账号时为 `None`。
    pub account: Option<AccountInfo>,
}

/// 一个 Agent 在调度器里的全部运行时状态。
///
/// Agent 消失时整条丢弃——状态机、窗口、账号、失败计数一起走。
struct AgentState {
    /// 创建时分配的身份。状态存在表里、按 vendor 取，只能靠它认出
    /// 「await 回来后这已经是另一台状态机了」。
    id: u64,

    /// 读会话、回合与 token 的能力；每次探测都重新取（安装位置可能变了）。
    activity: Option<Arc<dyn ActivityCapability>>,

    /// 读额度的能力；同上。
    quota: Option<Arc<dyn QuotaCapability>>,

    /// 活动能力声明的、变化时该触发一次采集的目录。
    watched_directories: Vec<String>,

    /// 这个 Agent 的回合状态机，跨探测保留。
    machine: TurnStateMachine,

    /// 最近一次成功归一化的窗口；读取失败时保留不动。
    ///
    /// 与 [`AgentState::account`] 同属一次读数，写这两个字段的地方必须成对写，
    /// 理由见 [`RetainedQuota`]。
    windows: Vec<QuotaWindow>,

    /// 最近一次成功读到的账号；读取失败时保留不动。
    account: Option<AccountInfo>,

    /// 最近一次额度读取失败的原因；成功时为 `None`。
    quota_error: Option<QuotaError>,

    /// 连续失败次数，驱动读取节奏的退避。
    consecutive_failures: u32,

    /// 上次额度读取结束的时刻；从未读过为 `None`。
    last_read_at: Option<DateTime<Utc>>,

    /// 下一轮额度是否不受最小间隔约束（强制刷新）。
    force_quota: bool,
}

impl AgentState {
    fn new(
        vendor: &str,
        activity: Option<Arc<dyn ActivityCapability>>,
        quota: Option<Arc<dyn QuotaCapability>>,
        watched_directories: Vec<String>,
    ) -> Self {
        Self {
            id: NEXT_AGENT_ID.fetch_add(1, Ordering::Relaxed),
            activity,
            quota,
            watched_directories,
            machine: TurnStateMachine::new(vendor),
            windows: Vec::new(),
            account: None,
            quota_error: None,
            consecutive_failures: 0,
            last_read_at: None,
            force_quota: false,
        }
    }
}

/// 一条还开着的目录订阅：转发任务的句柄，丢掉它就等于退订。
struct WatchHandle(JoinHandle<()>);

impl Drop for WatchHandle {
    fn drop(&mut self) {
        // 转发任务被中止后，它持有的接收端随之丢掉，平台那边的发送端就此失效。
        self.0.abort();
    }
}

// =================================================================== 共享状态

/// 调度器全部会变的东西。一把 [`Mutex`] 罩住，两条线各自「锁 → 取 → 放锁 → await」。
struct SchedulerState {
    /// 厂商 id → 该 Agent 的运行时状态。探测不到的 Agent 不在这里。
    agents: BTreeMap<String, AgentState>,

    /// 目录 → 它的变化转发任务。按目录去重，两个 Agent 盯同一个目录只订一次。
    watches: BTreeMap<String, WatchHandle>,

    /// 额度线算出来、等着下一次组装报告时一起发的告警事件。
    pending_quota_events: Vec<(HudEvent, Option<String>)>,

    /// 目录变化汇流通道的发送端，**只在起跑期间存在**。
    ///
    /// 「有没有发送端」就编码了「起跑了没有」：没起跑或已停机时它是 `None`，
    /// 既不会建订阅，转发任务在停机后也无处可发。
    change_tx: Option<mpsc::Sender<()>>,

    started: bool,
    stopped: bool,

    /// 起跑世代号，[`Scheduler::stop`] 每次自增。
    ///
    /// `stopped` 一个人挡不住「停机期间还在途的那一轮」：[`Scheduler::start`] 会把它
    /// 复位，在途的那一轮 await 回来时看到的是 `false`，于是照旧提交批次、照旧把
    /// `first_activity_done` 置上，新一轮的首轮语义就被它顶掉了。所以每一轮在开头记下
    /// 世代号，之后每次检查都连世代号一起比，见 [`SchedulerState::superseded`]。
    generation: u64,
    quota_fetch_enabled: bool,
    quota_generation: u64,

    /// 探测过没有：[`Scheduler::start`] 据此决定要不要自己先探测一遍。
    detected: bool,

    /// 启动后的第一轮活动已经跑过没有。
    ///
    /// 一个标志管两件事（契约第五节）：那一轮既 `suppress` 回合事件，又走
    /// [`first_round_offset`] 的窗口内回读。[`Scheduler::stop`] 会把它复位，
    /// 所以「停了再起」也照样来一次。
    first_activity_done: bool,
}

impl SchedulerState {
    /// 这一轮还算不算数：停机了，或者已经不是它开跑时那个世代了。
    fn superseded(&self, generation: u64) -> bool {
        self.stopped || self.generation != generation
    }

    fn quota_superseded(&self, generation: u64, quota_generation: u64) -> bool {
        self.superseded(generation)
            || !self.quota_fetch_enabled
            || self.quota_generation != quota_generation
    }
}

/// 两条线共享的一切：端口句柄、参数与状态。
struct SchedulerInner {
    registry: Arc<AgentRegistry>,
    platform: Arc<dyn Platform>,
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    outlets: Vec<Arc<dyn Outlet>>,
    secret: String,
    history: TimeDelta,
    cadence: ReadCadence,
    watch_debounce: TimeDelta,
    activity_sweep: TimeDelta,
    state: Mutex<SchedulerState>,
    /// **已宣布键这条线**的互斥锁：谁要读改写它，谁先拿这把锁。
    ///
    /// 两条线是两个任务，多线程运行时下真能同时进来。锁罩住的是两段读改写：
    ///
    /// * [`SchedulerInner::publish_report`] 全段：`store.announced()` → 算回合事件 →
    ///   `mark_announced` → 按状态里的窗口算 `keep` → `prune_announced`；
    /// * [`SchedulerInner::read_quota`] 成功分支：把新窗口写进状态 →
    ///   `store.announced()` → `quota_alerts` → `mark_announced`。
    ///
    /// 两段各自都是读改写，交叉进来会出两种事：同一个回合被两条线各发一遍；或者活动线
    /// 按**旧**窗口算出的 `keep` 把额度线刚记下的新键裁掉，同一条额度告警于是发两遍。
    /// 后者要额度线这次读到的窗口标识或 `reset_at` 与活动线看到的那份不同才撞得上——
    /// 首次成功读数（状态里还一个窗口都没有）与窗口翻转那一刻都算，见
    /// `tests/scheduler_concurrency.rs`。
    ///
    /// 两段全程都没有 await，用普通的 `std::sync::Mutex` 串起来即可；取锁顺序一律
    /// `publish` → `state`，反着来会死锁。
    publish: Mutex<()>,
    /// 本机低额度阈值；在 `publish` 锁内更新，额度判定与裁键取同一快照。
    warning_quota_percent: AtomicU8,
    warning_rules: Mutex<QuotaWarningRules>,
    fetch_rules: Mutex<(QuotaFetchRules, Option<u32>)>,
    quota_changed: watch::Sender<()>,
}

/// 两条线的句柄。**不放进 [`SchedulerInner`]**：线任务自己持有
/// `Arc<SchedulerInner>`，把发送端也塞进去就成了引用环，通道永远不关、任务永远不退。
/// 放在外层的 [`Scheduler`] 上，`Scheduler` 一丢，发送端跟着丢，两条线自然收尾。
struct Lines {
    activity_tx: mpsc::Sender<Signal>,
    quota_tx: mpsc::Sender<Signal>,
}

/// 信号驱动的双线调度器。
pub struct Scheduler {
    inner: Arc<SchedulerInner>,
    lines: Mutex<Option<Lines>>,
}

impl Scheduler {
    /// 装好一台调度器。两条线要到 [`Scheduler::start`] 才起跑。
    pub fn new(config: SchedulerConfig) -> Self {
        Self {
            inner: Arc::new(SchedulerInner {
                registry: config.registry,
                platform: config.platform,
                store: config.store,
                clock: config.clock,
                outlets: config.outlets,
                secret: config.secret,
                history: config.history,
                cadence: config.cadence,
                watch_debounce: config.watch_debounce,
                activity_sweep: config.activity_sweep,
                publish: Mutex::new(()),
                warning_quota_percent: AtomicU8::new(QUOTA_THRESHOLDS[0] as u8),
                warning_rules: Mutex::new(BTreeMap::new()),
                fetch_rules: Mutex::new((BTreeMap::new(), None)),
                quota_changed: watch::Sender::new(()),
                state: Mutex::new(SchedulerState {
                    agents: BTreeMap::new(),
                    watches: BTreeMap::new(),
                    pending_quota_events: Vec::new(),
                    change_tx: None,
                    started: false,
                    stopped: false,
                    generation: 0,
                    quota_fetch_enabled: true,
                    quota_generation: 0,
                    detected: false,
                    first_activity_done: false,
                }),
            }),
            lines: Mutex::new(None),
        }
    }

    /// 重新探测一遍 Agent：新出现的补进来，消失的连它的状态机、窗口、失败计数
    /// 一起丢弃（客户端被卸载后不该继续显示它的会话）。
    ///
    /// Runtime 在启动时调一次，额度线每个周期前再调一次。
    pub async fn refresh_agents(&self) {
        self.inner.refresh_agents().await;
    }

    /// 把上次保留的报告里的额度现场填回对应 Agent：窗口是报告里的「上次成功值」，
    /// 用于展示与已宣布键的裁剪，不参与额度告警判定。
    ///
    /// **窗口与账号一起填**，理由见 [`RetainedQuota`]。
    ///
    /// 只认已经探测到的 Agent；报告里有、本机已经卸载的那些直接忽略。
    pub fn seed_retained_quotas(&self, by_vendor: BTreeMap<String, RetainedQuota>) {
        let mut guard = self.inner.lock_state();
        let guard_enabled = guard.quota_fetch_enabled;
        for (vendor, retained) in by_vendor {
            if let Some(state) = guard.agents.get_mut(&vendor) {
                if guard_enabled {
                    state.windows = retained.windows;
                }
                state.account = retained.account;
            }
        }
    }

    /// 当前探测到的厂商 id，字典序。
    ///
    /// 只读快照，给控制面用：[`Scheduler::stop`] 不清 `agents`，所以停下之后这份
    /// 名单仍然是「上次探测到的那些」，不会因为调度器停了就空掉。
    pub fn detected_vendors(&self) -> Vec<String> {
        // `agents` 是 `BTreeMap`，键本身已按字典序排好，`cloned()` 出来的顺序即是。
        let guard = self.inner.lock_state();
        guard.agents.keys().cloned().collect()
    }

    /// 当前探测到的各厂商能力摘要：`(has_quota, has_activity)`。
    pub fn detected_capabilities(&self) -> BTreeMap<String, (bool, bool)> {
        let guard = self.inner.lock_state();
        guard
            .agents
            .iter()
            .map(|(vendor, state)| {
                (
                    vendor.clone(),
                    (state.quota.is_some(), state.activity.is_some()),
                )
            })
            .collect()
    }

    /// 同步被禁用的厂商集合：立即从调度状态移除已禁用来源并发布新报告。
    pub fn sync_disabled(&self, disabled: &BTreeSet<String>) {
        let (started, generation, removed) = {
            let _publishing = self.inner.publish.lock().unwrap_or_else(|e| e.into_inner());
            let mut state = self.inner.lock_state();
            let before = state.agents.len();
            state.agents.retain(|vendor, _| !disabled.contains(vendor));
            let removed = state.agents.len() != before;
            if removed {
                state.quota_generation += 1;
                state.pending_quota_events.clear();
                self.inner.quota_changed.send_replace(());
            }
            (state.started, state.generation, removed)
        };
        if started && removed {
            self.inner.publish_report(false, generation);
        }
    }

    /// 更新低额度阈值。调用方保证范围 1–99；0% 用尽阈值始终保留。
    pub fn set_warning_quota_percent(&self, percent: u8) {
        assert!((1..=99).contains(&percent));
        let _publishing = self.inner.publish.lock().unwrap_or_else(|e| e.into_inner());
        self.inner
            .warning_quota_percent
            .store(percent, Ordering::Release);
    }

    /// 账号规则覆盖全局低额度阈值；None 关闭偏低告警，0% 用尽始终保留。
    pub fn set_warning_rules(&self, rules: QuotaWarningRules) {
        let _publishing = self.inner.publish.lock().unwrap_or_else(|e| e.into_inner());
        *self
            .inner
            .warning_rules
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = rules;
    }

    /// 更新获取频率并唤醒额度线，按上次读取时间重新排期。
    pub fn set_quota_fetch_rules(&self, rules: QuotaFetchRules, default_seconds: Option<u32>) {
        let next = (rules, default_seconds);
        {
            let mut current = self
                .inner
                .fetch_rules
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *current == next {
                return;
            }
            *current = next;
        }
        // 只重新计算到期时间，不设置 force_quota；通道满意味着已有唤醒待处理。
        if let Some((_, quota_tx)) = self.senders() {
            let _ = quota_tx.try_send(None);
        }
    }

    /// 关闭时使在途响应失效，开启时唤醒原额度线。账号归属继续供活动线使用。
    pub fn set_quota_fetch_enabled(&self, enabled: bool) {
        let (started, generation) = {
            let _publishing = self.inner.publish.lock().unwrap_or_else(|e| e.into_inner());
            let mut state = self.inner.lock_state();
            if state.quota_fetch_enabled == enabled {
                return;
            }
            state.quota_fetch_enabled = enabled;
            state.quota_generation += 1;
            state.pending_quota_events.clear();
            for agent in state.agents.values_mut() {
                agent.windows.clear();
                agent.quota_error = None;
                agent.consecutive_failures = 0;
                agent.last_read_at = None;
                agent.force_quota = false;
            }
            self.inner.quota_changed.send_replace(());
            (state.started, state.generation)
        };
        if started && !enabled {
            self.inner.publish_report(false, generation);
        }
    }

    pub(super) fn publish_retained_report(&self, mut report: UsageReport) {
        let _publishing = self.inner.publish.lock().unwrap_or_else(|e| e.into_inner());
        if !self.inner.lock_state().quota_fetch_enabled {
            report.quotas.clear();
            report.notices.clear();
        }
        let report = Arc::new(report);
        for outlet in &self.inner.outlets {
            outlet.publish(Arc::clone(&report));
        }
    }

    /// 告警、裁键和展示共用的阈值快照。
    pub fn quota_thresholds(&self) -> [f64; 2] {
        self.inner.quota_thresholds()
    }

    /// 两条线起跑：订阅目录变化、排上兜底定时器、跑启动首轮活动，再放额度线走。
    ///
    /// 只等活动首轮（它是文件 IO，很快，而且用户希望一启动就看到会话）；额度线
    /// 要拉子进程，自己在后台跑，不挡启动。
    pub async fn start(&self) {
        let (needs_detect, activity_tx, quota_tx) = {
            let mut guard = self.inner.lock_state();
            if guard.started {
                return;
            }
            guard.started = true;
            guard.stopped = false;

            let (activity_tx, activity_rx) = mpsc::channel(SIGNAL_CAPACITY);
            let (quota_tx, quota_rx) = mpsc::channel(SIGNAL_CAPACITY);
            let (change_tx, change_rx) = mpsc::channel(CHANGE_CAPACITY);
            guard.change_tx = Some(change_tx);
            let needs_detect = !guard.detected;

            // 两条线的任务句柄不留：丢掉 `JoinHandle` 不会中止任务，它们靠发送端被丢、
            // `recv()` 返回 `None` 退出。
            tokio::spawn(activity_line(
                Arc::clone(&self.inner),
                activity_rx,
                change_rx,
            ));
            tokio::spawn(quota_line(Arc::clone(&self.inner), quota_rx));
            *self.lines.lock().unwrap_or_else(|e| e.into_inner()) = Some(Lines {
                activity_tx: activity_tx.clone(),
                quota_tx: quota_tx.clone(),
            });
            (needs_detect, activity_tx, quota_tx)
        };

        // Runtime 会先探测再回填窗口，所以正常路径上这里已经探测过；单独用调度器
        // 的（测试、将来别的入口）不必记得先探测。
        if needs_detect {
            self.inner.refresh_agents().await;
        }
        {
            let mut guard = self.inner.lock_state();
            self.inner.sync_watches(&mut guard);
        }

        let (done_tx, done_rx) = oneshot::channel();
        if activity_tx.send(Some(done_tx)).await.is_ok() {
            let _ = done_rx.await;
        }
        if self.inner.is_stopped() {
            return;
        }
        let _ = quota_tx.send(None).await;
    }

    /// 强制刷新：活动线立刻读一轮，额度线所有 Agent 不受最小间隔约束读一次。
    ///
    /// **两条线都等**。强制刷新本来就是控制通道上「客户端在等新数据」的路径，
    /// 等完再返回语义更直，测试也不必靠放行若干轮微任务来收敛。
    pub async fn refresh(&self) {
        let Some((activity_tx, quota_tx)) = self.senders() else {
            return;
        };
        {
            let mut guard = self.inner.lock_state();
            if guard.stopped || !guard.started {
                return;
            }
            if guard.quota_fetch_enabled {
                for state in guard.agents.values_mut() {
                    state.force_quota = true;
                }
            }
        }
        let (quota_done_tx, quota_done_rx) = oneshot::channel();
        let (activity_done_tx, activity_done_rx) = oneshot::channel();
        let quota_queued = quota_tx.send(Some(quota_done_tx)).await.is_ok();
        let activity_queued = activity_tx.send(Some(activity_done_tx)).await.is_ok();
        if activity_queued {
            let _ = activity_done_rx.await;
        }
        if quota_queued {
            let _ = quota_done_rx.await;
        }
    }

    /// 排一个信号给额度线，等消化掉它的那一轮跑完。
    ///
    /// 生产上没人调它——[`Scheduler::start`] 明确不等额度线。它存在只为给调用方
    /// （主要是测试）一个确定的会合点：排一个信号、等它被消化，不需要任何
    /// 「放行 N 轮」的魔数。信号本身不带强制刷新，
    /// 所以不会凭空多读一次额度，最多多跑一轮探测与组装。
    pub async fn wait_quota_round(&self) {
        let Some((_, quota_tx)) = self.senders() else {
            return;
        };
        let (done_tx, done_rx) = oneshot::channel();
        if quota_tx.send(Some(done_tx)).await.is_ok() {
            let _ = done_rx.await;
        }
    }

    /// 停下来：收掉两条线、取消全部目录订阅，在跑的那一轮不再产生任何副作用。
    ///
    /// 不等在途的 `collect` / `read()`——引擎可能卡住，停止不该跟着卡住；每一步副作用
    /// 前都查过 `stopped`，两条线在跑下一轮之前也各查一次，停下之后没有人再动 Store
    /// 和出口。
    pub async fn stop(&self) {
        fn available<T>(mutex: &Mutex<T>) -> Option<MutexGuard<'_, T>> {
            match mutex.try_lock() {
                Ok(guard) => Some(guard),
                Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => None,
            }
        }
        // 发布和活动提交都可能在锁内等待磁盘。三把锁必须同时可得才提交停机，
        // 否则释放本轮全部 guard 后短暂等待，允许宿主超时取消且不忙转。
        let (_publishing, mut line_guard, mut guard) = loop {
            {
                if let (Some(publishing), Some(lines), Some(state)) = (
                    available(&self.inner.publish),
                    available(&self.lines),
                    available(&self.inner.state),
                ) {
                    break (publishing, lines, state);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        };
        let lines = line_guard.take();
        drop(line_guard);
        {
            guard.stopped = true;
            guard.started = false;
            // 世代号一进一出：在途的那一轮从此不算数，哪怕 `start` 马上把 `stopped` 复位。
            guard.generation += 1;
            // [`Scheduler::start`] 会把 stopped 复位，所以「停了再起」是条真路径，
            // 跨启动的残留要清掉：停机前算好却没发出去的告警不该在下一次启动时补发，
            // 重新启动的首轮也该和第一次启动一样 suppress（停机期间完成的回合只记为
            // 已宣布，不通知）、一样走一次窗口内回读。
            guard.pending_quota_events.clear();
            guard.first_activity_done = false;
            guard.change_tx = None;
            guard.watches.clear();
        }
        drop(guard);
        // 丢掉两条线的发送端，它们的 `recv()` 随即返回 `None`，循环当场退出。
        drop(lines);
    }

    fn senders(&self) -> Option<(mpsc::Sender<Signal>, mpsc::Sender<Signal>)> {
        let guard = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .as_ref()
            .map(|lines| (lines.activity_tx.clone(), lines.quota_tx.clone()))
    }
}

// ===================================================================== 两条线

/// 活动线：目录变化（去抖）、兜底定时器与显式请求三路信号合流，一轮接一轮地串行跑。
///
/// 去抖语义：窗口内的连续变化只促成一次读取，窗口从**最后一次**变化算起。
/// 兜底定时器的节奏与这一轮读多久无关——下一次到期时刻在这一轮开跑前就定好了。
async fn activity_line(
    inner: Arc<SchedulerInner>,
    mut requests: mpsc::Receiver<Signal>,
    mut changes: mpsc::Receiver<()>,
) {
    let mut next_sweep_at = inner.clock.now() + inner.activity_sweep;
    let mut debounce_until: Option<DateTime<Utc>> = None;
    let mut waiters: Vec<oneshot::Sender<()>> = Vec::new();

    loop {
        let now = inner.clock.now();
        let deadline = match debounce_until {
            Some(at) if at < next_sweep_at => at,
            _ => next_sweep_at,
        };
        tokio::select! {
            // 固定优先级而不是随机：停机时两个通道一起关，要让「关了就退出」先被看到。
            biased;
            request = requests.recv() => match request {
                Some(waiter) => waiters.extend(waiter),
                None => break,
            },
            change = changes.recv() => match change {
                // 去抖窗口从最后一次变化算起：每来一条就把到期时刻往后推。
                //
                // 这里必须**重新读一次**时钟，不能用进 `select!` 之前的那个 `now`：
                // 这条线可能刚在兜底定时器上睡了 60 秒，那个 `now` 最多陈旧一整个兜底
                // 周期。拿陈旧值加窗口，`debounce_until` 会落在过去，下一圈
                // `deadline - now` 为负、`sleep` 立刻返回，去抖当场归零；连续变化时
                // 窗口也会系统性地短一个事件间隔。
                Some(()) => {
                    debounce_until = Some(inner.clock.now() + inner.watch_debounce);
                    continue;
                }
                None => break,
            },
            () = inner.clock.sleep(deadline - now) => {
                if deadline == next_sweep_at {
                    // 按**睡醒之后**的时刻追赶到下一个还没到的到期点。一轮跑得比兜底周期
                    // 长（或者机器睡过去一阵）时，只加一个周期会让到期时刻停在过去：
                    // 下一圈 `deadline - now` 为负、`sleep` 立刻返回，于是错过多少个周期
                    // 就背靠背补跑多少轮。兜底只是「别漏读」，不是要把欠的都补上。
                    next_sweep_at += inner.activity_sweep;
                    // 周期非正是配置写错了，加一个周期就走，不在这里空转。
                    if inner.activity_sweep > TimeDelta::zero() {
                        let woke_at = inner.clock.now();
                        while next_sweep_at <= woke_at {
                            next_sweep_at += inner.activity_sweep;
                        }
                    }
                }
                if debounce_until == Some(deadline) {
                    debounce_until = None;
                }
            }
        }

        if inner.is_stopped() {
            break;
        }
        // 「在跑就记一个跑完再来一轮」：排到这一刻的信号合成一轮，这一轮期间再来的
        // 留在通道里，下一圈循环立刻再跑一轮，一条都不丢。
        while let Ok(request) = requests.try_recv() {
            waiters.extend(request);
        }
        run_guarded(&inner, Line::Activity).await;
        for waiter in waiters.drain(..) {
            let _ = waiter.send(());
        }
    }
}

/// 额度线：显式请求与「最早到期的那个 Agent 说了算」的定时器两路合流，全局串行。
async fn quota_line(inner: Arc<SchedulerInner>, mut requests: mpsc::Receiver<Signal>) {
    let mut waiters: Vec<oneshot::Sender<()>> = Vec::new();
    // 起跑后先等 [`Scheduler::start`] 的那个信号，不自己先跑一轮。
    let mut delay: Option<TimeDelta> = None;
    let mut changed = inner.quota_changed.subscribe();

    loop {
        tokio::select! {
            biased;
            request = requests.recv() => match request {
                Some(waiter) => waiters.extend(waiter),
                None => break,
            },
            _ = changed.changed() => {}
            () = sleep_or_never(inner.clock.as_ref(), delay) => {}
        }

        if inner.is_stopped() {
            break;
        }
        while let Ok(request) = requests.try_recv() {
            waiters.extend(request);
        }
        changed.borrow_and_update();
        run_guarded(&inner, Line::Quota).await;
        for waiter in waiters.drain(..) {
            let _ = waiter.send(());
        }
        // 一轮收尾时才排下一次唤醒：下一次什么时候，始终是一次显式决定。
        delay = inner.next_quota_delay();
    }
}

/// `Some(d)` 就睡 `d`，`None` 就永远不醒——用来表达「这条线现在没有定时器」。
///
/// 写成一个具名函数是因为 `select!` 的分支要的是一个 future，而不是一个 `if`。
async fn sleep_or_never(clock: &dyn Clock, delay: Option<TimeDelta>) {
    match delay {
        Some(delay) => clock.sleep(delay).await,
        None => std::future::pending().await,
    }
}

/// 两条线的标识，只给 [`run_guarded`] 用。
enum Line {
    Activity,
    Quota,
}

/// 跑一轮，并且**不让这一轮的 panic 跑出这条线**。
///
/// 两条线都没人 `await`，一轮里逃出去的失败没有任何地方接得住，会直接带走整条线。
/// 而能出事的地方只剩 panic——`Store` 端口不返回 `Result`，出口的 `publish` / `emit`
/// 是发送即忘，
/// `?` 一个都兜不住。所以把一轮整个 `tokio::spawn` 出去，在**任务边界**用 `JoinHandle`
/// 的 `Err(JoinError)` 收敛：一轮塌了就等下一个信号再来一轮——少一次刷新，好过守护进程
/// 消失。
async fn run_guarded(inner: &Arc<SchedulerInner>, line: Line) {
    let inner = Arc::clone(inner);
    let round = tokio::spawn(async move {
        match line {
            Line::Activity => inner.activity_round().await,
            Line::Quota => inner.quota_round().await,
        }
    });
    // 一轮塌了就只是少一次刷新；panic 的现场由默认的 panic hook 打到 stderr
    // （本仓没有人调 `std::panic::set_hook`）。
    let _ = round.await;
}

// ============================================================= 两条线的实现

impl SchedulerInner {
    fn quota_thresholds(&self) -> [f64; 2] {
        [
            self.warning_quota_percent.load(Ordering::Acquire) as f64,
            0.0,
        ]
    }

    fn thresholds_for(&self, window: &QuotaWindow, current_account_key: Option<&str>) -> Vec<f64> {
        let rules = self.warning_rules.lock().unwrap_or_else(|e| e.into_inner());
        let account_key = window.account_key.as_deref().or(current_account_key);
        crate::domain::quota_alerts::resolve_warning_thresholds(
            rules
                .get(&(window.vendor.clone(), account_key.map(str::to_owned)))
                .copied(),
            &self.quota_thresholds(),
        )
    }

    /// 锁一次调度器状态。
    ///
    /// 一轮里任何地方 panic 都不许终结这条线（契约第四节），而 `std::sync::Mutex`
    /// 默认的做法是「持锁时 panic → 锁中毒 → 之后每次 `lock()` 都失败」，那等于让一次
    /// panic 永久废掉两条线。所以这里显式把被毒化的数据取出来接着用——
    /// 一轮失败不该让后面每一轮都拿不到锁。
    fn lock_state(&self) -> MutexGuard<'_, SchedulerState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_stopped(&self) -> bool {
        self.lock_state().stopped
    }

    /// 见 [`SchedulerState::superseded`]。
    fn superseded(&self, generation: u64) -> bool {
        self.lock_state().superseded(generation)
    }

    /// 见 [`Scheduler::refresh_agents`]。
    async fn refresh_agents(&self) {
        self.lock_state().detected = true;
        // 探测要拉 IO，锁必须先放掉。
        let detected = self.registry.refresh().await;

        let mut guard = self.lock_state();
        let mut seen = BTreeSet::new();
        for agent in detected {
            let vendor = agent.vendor().to_string();
            seen.insert(vendor.clone());
            let watched = agent
                .activity
                .as_ref()
                .map(|activity| activity.watched_directories().to_vec())
                .unwrap_or_default();
            match guard.agents.entry(vendor.clone()) {
                Entry::Vacant(slot) => {
                    slot.insert(AgentState::new(
                        &vendor,
                        agent.activity,
                        agent.quota,
                        watched,
                    ));
                }
                Entry::Occupied(mut slot) => {
                    // 能力对象每次探测都重新取（安装位置可能变了），运行时状态照旧。
                    let existing = slot.get_mut();
                    existing.activity = agent.activity;
                    existing.quota = agent.quota;
                    existing.watched_directories = watched;
                }
            }
        }
        guard.agents.retain(|vendor, _| seen.contains(vendor));
        self.sync_watches(&mut guard);
    }

    /// 按当前 Agent 集合调整目录订阅：该盯的盯上，不再有人盯的取消。
    fn sync_watches(&self, state: &mut SchedulerState) {
        let mut wanted = BTreeSet::new();
        for vendor in self.registry.enabled_vendors() {
            let Some(agent) = state.agents.get(&vendor) else {
                continue;
            };
            if agent.activity.is_none() {
                continue;
            }
            wanted.extend(agent.watched_directories.iter().cloned());
        }
        // 丢掉 [`WatchHandle`] 就是退订：转发任务被中止，它手里的接收端随之消失。
        state
            .watches
            .retain(|directory, _| wanted.contains(directory));

        if state.stopped {
            return;
        }
        // 没起跑就不建订阅。
        let Some(change_tx) = state.change_tx.clone() else {
            return;
        };
        for directory in wanted {
            if state.watches.contains_key(&directory) {
                continue;
            }
            // 盯不上（目录不存在、平台不支持）不致命：兜底定时器照样会读。
            let Ok(mut receiver) = self.platform.fs().watch(&directory) else {
                continue;
            };
            let change_tx = change_tx.clone();
            let task = tokio::spawn(async move {
                // 每条变化都只当作一个「有变化」的信号，去抖归活动线；通道满了就丢，
                // 信号不需要计数。
                while receiver.recv().await.is_some() {
                    let _ = change_tx.try_send(());
                }
            });
            state.watches.insert(directory, WatchHandle(task));
        }
    }

    /// 按 Registry 的 adapter 顺序列出现存 Agent 的 `(vendor, id)`。
    fn ordered_states(&self, state: &SchedulerState) -> Vec<(String, u64)> {
        self.registry
            .enabled_vendors()
            .into_iter()
            .filter_map(|vendor| state.agents.get(&vendor).map(|agent| (vendor, agent.id)))
            .collect()
    }

    // ------------------------------------------------------------------ 活动线

    /// 一轮活动：按 Agent 顺序串行 collect 并提交，最后裁会话、组装报告。
    async fn activity_round(self: &Arc<Self>) {
        // 锁里只取这一轮要用的句柄，取完就放——下面每个 `collect` 都是 await。
        // 世代号也在这里记下，之后每次检查都连它一起比（见 [`SchedulerState::superseded`]）。
        let (targets, first_round, generation) = {
            let guard = self.lock_state();
            if guard.stopped {
                return;
            }
            let generation = guard.generation;
            let targets: Vec<(String, u64, Arc<dyn ActivityCapability>)> = self
                .ordered_states(&guard)
                .into_iter()
                .filter_map(|(vendor, id)| {
                    let agent = guard.agents.get(&vendor)?;
                    let activity = Arc::clone(agent.activity.as_ref()?);
                    Some((vendor, id, activity))
                })
                .collect();
            // 方案 B 的判定与 suppress 同源：读的是同一个标志，同一轮生效。
            (targets, !guard.first_activity_done, generation)
        };

        let mut completed = true;
        for (vendor, id, activity) in targets {
            if self.superseded(generation) {
                return;
            }
            let now = self.clock.now();
            let store = Arc::clone(&self.store);
            // 偏移回调直接接 Store：它是同步端口，不必跨 await 持锁。首轮多套一层
            // [`first_round_offset`]（按本轮 `now` 与会话窗口判断），这是方案 B 的全部落地面。
            let history = self.history;
            let offset_of: OwnedOffsetLookup = if first_round {
                Arc::new(move |path: &str| first_round_offset(store.offset(path), now, history))
            } else {
                Arc::new(move |path: &str| store.offset(path))
            };
            let inner = Arc::clone(self);
            // 每个完整文件立即提交，锁与证据内存不再覆盖整个厂商的历史。
            // 在任务边界隔离采集或提交 panic，已提交文件保留，未提交游标下轮重试。
            let result = tokio::spawn(async move {
                let mut accepted = true;
                activity
                    .collect_stream(now, &*offset_of, &mut |batch| {
                        accepted = inner.commit_activity_batch(&vendor, id, generation, batch);
                        accepted
                    })
                    .await
                    .map(|()| accepted)
            })
            .await;
            completed &= matches!(result, Ok(Ok(true)));
        }

        if self.superseded(generation) {
            return;
        }
        let now = self.clock.now();
        let suppress = {
            let mut guard = self.lock_state();
            if guard.superseded(generation) {
                return;
            }
            for (vendor, _) in self.ordered_states(&guard) {
                if let Some(state) = guard.agents.get_mut(&vendor) {
                    state.machine.prune(now, self.history);
                }
            }
            // 启动前就已完成的回合只记为已宣布、不通知，所以只有首轮 suppress。
            !guard.first_activity_done
        };
        self.publish_report(suppress, generation);
        // 首轮报告先把旧回合记为已宣布，再结束抑制；否则额度线可能抢先发布旧回合。
        // 中途失败时，下轮继续首轮预热与抑制，不能把余下旧回合当新事件。
        if completed {
            let mut guard = self.lock_state();
            if !guard.superseded(generation) {
                guard.first_activity_done = true;
            }
        }
    }

    /// 每文件沿用撤回 → 状态机 → 记账 → 偏移的顺序；锁只覆盖一个文件。
    /// 停机、世代变化、重新探测替换实例后，接收器拒绝后续所有文件。
    fn commit_activity_batch(
        &self,
        vendor: &str,
        id: u64,
        generation: u64,
        batch: ActivityBatch,
    ) -> bool {
        let mut guard = self.lock_state();
        if guard.superseded(generation) {
            return false;
        }
        let Some(state) = guard.agents.get_mut(vendor) else {
            return false;
        };
        if state.id != id {
            return false;
        }
        for source in &batch.reset_sources {
            self.store.forget_source(source);
        }
        let events: Vec<UsageEvent> = batch
            .evidence
            .iter()
            .filter_map(|evidence| UsageEvent::from_evidence(evidence, vendor))
            .collect();
        state.machine.ingest_all(batch.evidence);
        self.store.record_usage(&events);
        for (path, offset) in batch.offsets {
            self.store.save_offset(&path, offset);
        }
        true
    }

    // ------------------------------------------------------------------ 额度线

    /// 一轮额度：先重新探测，再把到期的 Agent 按到期先后**串行**读一遍。
    async fn quota_round(self: &Arc<Self>) {
        // 世代号在第一次取锁时记下，之后每次检查都连它一起比。
        let (generation, quota_generation) = {
            let guard = self.lock_state();
            if guard.stopped {
                return;
            }
            (guard.generation, guard.quota_generation)
        };
        self.refresh_agents().await;
        if self.superseded(generation) {
            return;
        }
        let now = self.clock.now();
        let mut due: Vec<DueRead> = Vec::new();
        {
            let mut guard = self.lock_state();
            if guard.quota_superseded(generation, quota_generation) {
                return;
            }
            for (order, (vendor, id)) in self.ordered_states(&guard).into_iter().enumerate() {
                let Some(state) = guard.agents.get_mut(&vendor) else {
                    continue;
                };
                let Some(quota) = state.quota.clone() else {
                    continue;
                };
                let at = self.next_read_at(&vendor, state, now);
                if at > now {
                    continue;
                }
                // 强制刷新只促成这一次读取，读没读成都不再免下一次的最小间隔。
                state.force_quota = false;
                due.push((at, order, vendor, id, quota));
            }
        }
        // 最早到期的先读；同刻按 Agent 顺序，结果可复现。
        due.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, vendor, id, quota) in due {
            // 读之前再确认它还在：上一次 await 期间可能已经被丢弃了。
            {
                let guard = self.lock_state();
                if guard.quota_superseded(generation, quota_generation) {
                    return;
                }
                if guard.agents.get(&vendor).is_none_or(|state| state.id != id) {
                    continue;
                }
            }
            self.read_quota(&vendor, id, quota, generation, quota_generation)
                .await;
        }
        self.publish_report(false, generation);
    }

    /// 读一个 Agent 的额度并落地结果。这是额度线唯一拉引擎的地方，由
    /// [`SchedulerInner::quota_round`] 串行 `await`，所以同一时刻绝不会有第二个
    /// `read()` 在飞。
    async fn read_quota(
        self: &Arc<Self>,
        vendor: &str,
        id: u64,
        quota: Arc<dyn QuotaCapability>,
        generation: u64,
        quota_generation: u64,
    ) {
        // adapter 自己 panic 与它返回 `QuotaError` 一样，只是一次读取失败。
        // 端口的错误类型已经钉死成 `QuotaError`，别的失败类型进不来，
        // 所以要兜的只有 panic 这一种。
        let inner = Arc::clone(self);
        let mut changed = self.quota_changed.subscribe();
        let reading = match tokio::spawn(async move {
            let mut read = quota.read();
            tokio::select! {
                biased;
                _ = changed.changed() => None,
                result = poll_fn(|cx| {
                    // 每次推动适配器前与开关串行，包括 Claude 的后续登录状态探针。
                    // guard 只跨一次 poll；Pending 返回后立即释放。
                    let guard = inner.lock_state();
                    if guard.quota_superseded(generation, quota_generation) {
                        return Poll::Ready(None);
                    }
                    read.as_mut().poll(cx).map(Some)
                }) => result,
            }
        })
        .await
        {
            Ok(Some(reading)) => reading,
            Ok(None) => return,
            Err(error) if error.is_panic() => Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                "PanicInQuotaRead",
            )),
            // 任务被 abort：只会发生在停机路径上，什么都不用记。
            Err(_) => return,
        };

        if !self
            .lock_state()
            .quota_superseded(generation, quota_generation)
        {
            match reading {
                Ok(reading) => {
                    let normalized = normalize_quota(vendor, &reading, &self.secret);
                    // 从「把新窗口写进状态」一直到「已宣布键落库」是一段读改写，与
                    // [`SchedulerInner::publish_report`] 里「按状态里的窗口算 keep →
                    // `prune_announced`」互斥，见 [`SchedulerInner::publish`] 的说明。
                    // 锁必须罩住写状态那一步：只罩住告警那几行的话，活动线仍可能先读到
                    // **旧**窗口、再被这里插进去记下新键，然后按旧窗口裁掉它。
                    //
                    // 这一段全程没有 await（Store 端口是同步的，`quota_alerts` 是纯函数），
                    // 所以 `std::sync::Mutex` 够用，「锁不跨 await」照旧成立。
                    let _publishing = self.publish.lock().unwrap_or_else(|e| e.into_inner());
                    {
                        let mut guard = self.lock_state();
                        if guard.quota_superseded(generation, quota_generation) {
                            return;
                        }
                        // 拉取期间它可能被重新探测丢掉了：丢掉的状态不该再被写回去。
                        //
                        // 直接 `return`，采样与告警一并跳过：这份读数属于一台已经卸载
                        // 或被重新探测掉的 Agent，为它落采样、为它发「额度不足」都没有
                        // 意义，而告警还会把已宣布键写进 Store、影响下一次的去重。
                        // 失败分支同理。
                        let Some(state) = guard.agents.get_mut(vendor) else {
                            return;
                        };
                        if state.id != id {
                            return;
                        }
                        // 替换窗口只为展示与裁键：告警只看本次读数，不需要旧窗口参与判定。
                        state.windows = normalized.windows.clone();
                        state.account = normalized.account.clone();
                        state.quota_error = None;
                        state.consecutive_failures = 0;
                    }
                    self.store.append_quota_samples(&normalized.samples);
                    let mut announced = self.store.announced();
                    let mut events = Vec::new();
                    for window in &normalized.windows {
                        let outcome = quota_alerts(
                            std::slice::from_ref(window),
                            &announced,
                            &self.thresholds_for(
                                window,
                                normalized
                                    .account
                                    .as_ref()
                                    .map(|account| account.key.as_str()),
                            ),
                        );
                        for key in &outcome.newly_announced {
                            self.store.mark_announced(key);
                            announced.insert(key.clone());
                        }
                        let account = window
                            .account_key
                            .clone()
                            .or_else(|| normalized.account.as_ref().map(|a| a.key.clone()));
                        events.extend(
                            outcome
                                .events
                                .into_iter()
                                .map(|event| (event, account.clone())),
                        );
                    }
                    self.lock_state().pending_quota_events.extend(events);
                }
                Err(error) => {
                    // 上次成功的窗口与账号一律保留：报告里继续显示旧值和它的
                    // observed_at，notices 说明这次为什么没读到。
                    let mut guard = self.lock_state();
                    if guard.quota_superseded(generation, quota_generation) {
                        return;
                    }
                    let Some(state) = guard.agents.get_mut(vendor) else {
                        return;
                    };
                    if state.id != id {
                        return;
                    }
                    state.quota_error = Some(error);
                    state.consecutive_failures += 1;
                }
            }
        }

        // 记的是这次读取**结束**的时刻——最小间隔量的是两次读取之间的空档，
        // 引擎慢的时候不该刚收尾就再拉一次。
        //
        // 这里的 `state.id == id` 今天杀不死：上面两个分支一旦发现 id 不符就已经
        // `return` 了，走到这儿的只剩「id 相符」与「停机时跳过整个 match」两条路。
        // 留着是防着将来有人把那两个 `return` 改成 `break`/落空——写它的成本是一次
        // 整数比较，漏它的代价是把一次读取的时刻记到别人头上、白压 300 秒不读。
        let now = self.clock.now();
        let mut guard = self.lock_state();
        // 停机再起之后回来的旧轮同样不许记：它会把新一轮的最小间隔白白往后推。
        if guard.quota_superseded(generation, quota_generation) {
            return;
        }
        if let Some(state) = guard.agents.get_mut(vendor)
            && state.id == id
        {
            state.last_read_at = Some(now);
        }
    }

    /// 把额度线的下一次唤醒排上：最早到期的那个 Agent 说了算。
    fn next_quota_delay(&self) -> Option<TimeDelta> {
        let now = self.clock.now();
        let guard = self.lock_state();
        if guard.stopped || !guard.started {
            return None;
        }
        // 关闭时只保留低频本机探测，供活动线发现新安装的 Agent。
        if !guard.quota_fetch_enabled {
            return Some(self.cadence.min_interval);
        }
        let mut earliest: Option<DateTime<Utc>> = None;
        for (vendor, _) in self.ordered_states(&guard) {
            let Some(state) = guard.agents.get(&vendor) else {
                continue;
            };
            if state.quota.is_none() {
                continue;
            }
            let at = self.next_read_at(&vendor, state, now);
            if earliest.is_none_or(|current| at < current) {
                earliest = Some(at);
            }
        }
        // 一个能读额度的 Agent 都没有时也要继续醒来：额度线顺带做重新探测，
        // 用户装了新客户端得有人发现。
        let delay = match earliest {
            Some(at) => at - now,
            None => self.cadence.min_interval,
        };
        Some(delay.max(TimeDelta::zero()))
    }

    /// 按当前账号选择间隔；历史账号规则不会提前作用于其它账号。
    fn next_read_at(&self, vendor: &str, state: &AgentState, now: DateTime<Utc>) -> DateTime<Utc> {
        let key = (
            vendor.to_owned(),
            state.account.as_ref().map(|account| account.key.clone()),
        );
        let fallback_key = (vendor.to_owned(), None);
        let seconds = {
            let (rules, default_seconds) =
                &*self.fetch_rules.lock().unwrap_or_else(|e| e.into_inner());
            rules
                .get(&key)
                .or_else(|| rules.get(&fallback_key))
                .copied()
                .or(*default_seconds)
        };
        let cadence = seconds.map_or(self.cadence, |seconds| {
            self.cadence.with_fetch_interval(seconds)
        });
        let at = next_read_at(&cadence, state, now);
        if seconds.is_some()
            && !state.force_quota
            && let Some(last) = state.last_read_at
        {
            // 退避仍用原有 60 秒基数，但不得短于用户指定间隔。
            return at.max(last + cadence.running);
        }
        at
    }

    // ------------------------------------------------------------ 报告与事件

    /// 组装一份报告，算出该发的事件，落库并发布。两条线跑完一轮都走这里。
    ///
    /// 出口的 `emit` / `publish` 与 Store 的写都在**放锁之后**：它们是别人的实现，
    /// 允许抛（这里就是 panic），不该在持锁时炸。
    ///
    /// 本函数按状态里的窗口算 `keep` 再 `prune_announced`，而 `keep` 只由窗口标识、
    /// `reset_at` 与阈值决定，与剩余百分比无关。所以只要额度线能在「本函数读到窗口」
    /// 与「本函数裁键」之间把一把**新名字**的键记进 Store，那把键就会被按旧窗口算出的
    /// `keep` 裁掉，下次读数于是把同一条告警再报一遍。[`SchedulerInner::read_quota`]
    /// 的成功分支因此与本函数同取 [`SchedulerInner::publish`]，两段整体互斥；
    /// 回归用例在 `tests/scheduler_concurrency.rs`。
    fn publish_report(&self, suppress_turn_events: bool, generation: u64) {
        let mut suppress_turn_events = suppress_turn_events;
        // 整个组装-发布段对两条线互斥，见 [`SchedulerInner::publish`] 的说明。
        let _publishing = self.publish.lock().unwrap_or_else(|e| e.into_inner());
        let now = self.clock.now();
        let vendors = self.registry.enabled_vendors();
        let notices = self.registry.notices();

        let mut slices: Vec<AgentSlice> = Vec::new();
        let quota_events = {
            let mut guard = self.lock_state();
            if guard.superseded(generation) {
                return;
            }
            suppress_turn_events |= !guard.first_activity_done;
            // 切片顺序按 Registry 的 adapter 顺序，结果可复现；探测不到的 Agent 也占
            // 一格，好让它的 notice 进报告。
            for vendor in &vendors {
                let Some(state) = guard.agents.get(vendor) else {
                    if guard.quota_fetch_enabled
                        && let Some(notice) = notices.get(vendor)
                    {
                        slices.push(AgentSlice {
                            quota_error: Some(notice.clone()),
                            ..AgentSlice::new(vendor.clone())
                        });
                    }
                    continue;
                };
                let snapshot = state.activity.as_ref().map(|_| state.machine.snapshot(now));
                slices.push(AgentSlice {
                    vendor: vendor.clone(),
                    activity: snapshot,
                    quotas: state.windows.clone(),
                    quota_error: state.quota_error.clone(),
                    account: state.account.clone(),
                });
            }
            // 事件两路：回合走 turn_events，额度告警在读取时就算好了（只看本次读数
            // 是否处于阈值或以下），都用 Store 持久化的已宣布集合去重。
            std::mem::take(&mut guard.pending_quota_events)
        };

        let report = assemble_report(
            now,
            self.history,
            &slices,
            // 今日用量独立于会话展示窗口；夏令时回拨日可能长达 25 小时。
            self.store
                .token_buckets(now - self.history.max(TimeDelta::hours(48))),
        );

        let mut events = Vec::new();
        // 快照与窗口都从 `slices` 借：它们就是切片里的那两个字段，另存一份只是多一次深拷贝。
        let mut keep: BTreeSet<String> = BTreeSet::new();
        for snapshot in slices.iter().filter_map(|slice| slice.activity.as_ref()) {
            let announced: HashSet<String> = self.store.announced().into_iter().collect();
            let outcome = turn_events(snapshot, &announced, suppress_turn_events, now);
            for key in &outcome.newly_announced {
                self.store.mark_announced(key);
            }
            let TurnEventOutcome {
                events: new_events,
                newly_announced,
            } = outcome;
            events.extend(new_events);
            keep.extend(keep_announced(snapshot, newly_announced));
        }

        // 额度告警键：已经成功读到窗口的 Agent 以它当前的窗口为准；一个窗口都还没读到
        // 的（刚启动、或这一轮读失败）先把它名下的旧键整段留着——键里带厂商前缀，认得出
        // 是谁的。不然重启后「第一次成功读数」会因为已宣布键被裁掉，把上次运行早就报过
        // 的阈值再报一遍。代价是一个始终读不到额度的 Agent 的旧键会一直留着，数量是
        // 窗口数 × 阈值数，有界。
        let announced_now = self.store.announced();
        let keep_all_of = |keep: &mut BTreeSet<String>, vendor: &str| {
            let prefix = format!("quota:{vendor}:");
            keep.extend(
                announced_now
                    .iter()
                    .filter(|key| key.starts_with(&prefix))
                    .cloned(),
            );
        };
        for slice in &slices {
            // 探测不到的 Agent 也占一格切片，但它的窗口恒空，交给下面那圈按 notice 定
            // 去留——`notices` 只记「这一轮没能用上的 Agent」，探测到的那些不在里面。
            if notices.contains_key(&slice.vendor) {
                continue;
            }
            if slice.quotas.is_empty() {
                keep_all_of(&mut keep, &slice.vendor);
                continue;
            }
            for window in &slice.quotas {
                keep.extend(quota_announced_keys_for_window(&announced_now, window).cloned());
            }
        }
        // 这一轮没探测到的 Agent 在 agents 里已经没有了，上面那圈轮不到它。只有「确认
        // 卸载」（NotInstalled）才该丢掉它的键；探测出错（EngineFailed）是偶发的——
        // detect 要列目录、找可执行文件，随时可能失败一次——丢了键，探测一恢复就把上次
        // 运行早就报过的阈值再报一遍。
        for (vendor, notice) in &notices {
            if notice.kind == QuotaErrorKind::NotInstalled {
                continue;
            }
            keep_all_of(&mut keep, vendor);
        }

        for outlet in &self.outlets {
            for (event, account) in &quota_events {
                outlet.emit_for_account(event.clone(), account.clone());
            }
            for event in &events {
                outlet.emit(event.clone());
            }
        }
        self.store.retain(&report);
        let report: Arc<UsageReport> = Arc::new(report);
        for outlet in &self.outlets {
            outlet.publish(Arc::clone(&report));
        }
        // 被 history 裁掉的会话不会再回到快照里，所以裁掉它们的键不会导致重播。
        self.store.prune_announced(&keep);
    }
}

/// 算某个 Agent 的下次额度读取时间。活跃状态由快照推导，不另立字段。
fn next_read_at(cadence: &ReadCadence, state: &AgentState, now: DateTime<Utc>) -> DateTime<Utc> {
    let snapshot = state.activity.as_ref().map(|_| state.machine.snapshot(now));
    cadence.next_read_at(
        agent_activity_of(snapshot.as_ref()),
        state.last_read_at,
        state.consecutive_failures,
        now,
        state.force_quota,
    )
}

#[cfg(test)]
mod stop_lock_tests {
    use super::*;
    use crate::testing::{FakePlatform, FixedClock, HookedStore, StoreHooks, fixtures::t0};
    use std::time::Duration;

    async fn check_stop_can_be_cancelled(hold_state: bool) {
        let platform = Arc::new(FakePlatform::new());
        let scheduler = Arc::new(Scheduler::new(SchedulerConfig::new(
            Arc::new(AgentRegistry::new(
                vec![],
                platform.clone(),
                BTreeSet::new(),
            )),
            platform,
            Arc::new(HookedStore::new(StoreHooks::default())),
            Arc::new(FixedClock::new(t0())),
            vec![],
            "test-secret",
        )));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn({
            let scheduler = Arc::clone(&scheduler);
            move || {
                let hold = || {
                    entered_tx.send(()).unwrap();
                    // 旧实现会阻塞 timeout 的 poll；兜底释放让红测试也能结束。
                    let _ = release_rx.recv_timeout(Duration::from_secs(1));
                };
                if hold_state {
                    let _guard = scheduler.inner.state.lock().unwrap();
                    hold();
                } else {
                    let _guard = scheduler.lines.lock().unwrap();
                    hold();
                }
            }
        });
        entered_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        let timed_out = tokio::time::timeout(Duration::from_millis(20), scheduler.stop())
            .await
            .is_err();
        // 取消时不得遗留已获取的 publish 锁。
        assert!(scheduler.inner.publish.try_lock().is_ok());
        let _ = release_tx.send(());
        holder.join().unwrap();
        assert!(timed_out, "等待同步锁阻塞了停机 timeout");
        scheduler.stop().await;
    }

    #[tokio::test]
    async fn stop_can_be_cancelled_while_activity_holds_state() {
        check_stop_can_be_cancelled(true).await;
    }

    #[tokio::test]
    async fn stop_can_be_cancelled_while_lines_are_locked() {
        check_stop_can_be_cancelled(false).await;
    }
}
