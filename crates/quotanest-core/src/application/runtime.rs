//! Runtime：核心的唯一入口。装配 Registry、Scheduler 与各出口，管启停与强制刷新。
//!
//! 启动顺序见 docs/05-server-architecture.md「实现顺序」第 4 步：先把上次保留的
//! 报告直接 publish 出去（用户不用等第一次采集），并把其中各 vendor 的窗口填回
//! 对应 Agent——它是报告里的「上次成功值」，供展示与已宣布键的裁剪用，不参与额度
//! 告警判定；随后 Registry 检测、出口 start、Scheduler 两条线起跑。停止时反序。
//!
//! # 三处值得知道的取舍
//!
//! 1. **节奏参数在 [`RuntimeConfig`] 里，不在 [`Runtime::new`] 的参数表上**。
//!    `cadence` / `watch_debounce` / `activity_sweep` 本来就是「一次运行的配置」，
//!    而 [`Runtime::new`] 已经要收五个端口句柄，再挂三个位置参数只会更难读。
//! 2. **[`Runtime::start`] 返回 [`PortResult`]**：出口起不来就整体起不来，
//!    已经起的那些回滚掉，错误交给调用方。
//! 3. **[`Runtime::stop`] 不返回错误**：停机路径上一个出口关不掉不该拦住别的出口，
//!    每个都关、错误各自丢掉——停机没有「失败」这个去处，
//!    调用方拿到错误也只能记一条日志。
//!
//! # 启停互斥
//!
//! [`Runtime::start`] 与 [`Runtime::stop`] 全程持有同一把锁，**从入口到返回、跨每一个
//! await**。控制面是并发的（桌面壳的每个命令各是一个任务），而两者都要在 await 中间
//! 修改「出口与调度器起没起」这一份外部状态，光靠原子标志挡不住：`stop` 若趁 `start`
//! 挂在出口的 `start()` 上时跑完停机流程，`start` 回来又会把调度器起起来——停不掉了。
//! 问题出在**跨 await 的状态转换不原子**，不是靠调整原子操作顺序能修的。
//! `started` 标志保留成原子只为 [`Runtime::status`] 与 [`Runtime::refresh`] 的无锁读
//! （控制面查状态很频繁，不该排在一次启动后面），它的**写一律发生在锁内**。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Mutex;

use chrono::TimeDelta;
use quotanest_protocol::models::UsageReport;

use crate::domain::ReadCadence;
use crate::ports::{AgentAdapter, Clock, Outlet, OutletContext, Platform, PortResult, Store};

use super::registry::AgentRegistry;
use super::scheduler::{RetainedQuota, Scheduler, SchedulerConfig};
use super::status::{AgentCatalogEntry, AgentStatus, RuntimeStatus};

/// 一次运行需要的全部配置。由守护进程从配置文件和命令行选项拼出来。
///
/// [`RuntimeConfig::secret`] 专用于账号标识的 HMAC，必须跨重启稳定，且与
/// [`RuntimeConfig::token`] 分开：配对 token 会因为重新配对而换，账号标识不该跟着换。
pub struct RuntimeConfig {
    /// 服务端的稳定 id，跨重启不变。
    pub server_id: String,

    /// 展示给用户看的服务端名称，默认取主机名。
    pub server_name: String,

    /// 配对令牌：客户端连接时必须出示。
    pub token: String,

    /// 账号标识 HMAC 用的服务端密钥。
    pub secret: String,

    /// 会话与报告的窗口。采集不看它，账本收全部历史。
    pub history: TimeDelta,

    /// 用户禁用的厂商 id：既不探测，也不记 notice。
    pub disabled_agents: BTreeSet<String>,

    /// 出口 id → 该出口的私有配置，原样进 [`OutletContext::config`]。
    pub outlet_config: BTreeMap<String, BTreeMap<String, String>>,

    /// 额度读取的节奏策略。有生产默认值，覆盖它主要是为了测试。
    pub cadence: ReadCadence,

    /// 目录变化的去抖窗口。有生产默认值，覆盖它主要是为了测试。
    pub watch_debounce: TimeDelta,

    /// 活动线的兜底周期。有生产默认值，覆盖它主要是为了测试。
    pub activity_sweep: TimeDelta,
}

impl RuntimeConfig {
    /// 四项身份参数必填；其余取生产默认值：保留期 24 小时、不禁用任何 Agent、
    /// 出口没有私有配置、默认节奏、去抖 2 秒、兜底 60 秒。
    pub fn new(
        server_id: impl Into<String>,
        server_name: impl Into<String>,
        token: impl Into<String>,
        secret: impl Into<String>,
    ) -> Self {
        Self {
            server_id: server_id.into(),
            server_name: server_name.into(),
            token: token.into(),
            secret: secret.into(),
            history: TimeDelta::hours(24),
            disabled_agents: BTreeSet::new(),
            outlet_config: BTreeMap::new(),
            cadence: ReadCadence::new(),
            watch_debounce: TimeDelta::seconds(2),
            activity_sweep: TimeDelta::seconds(60),
        }
    }
}

/// 把配置、端口实现和 adapter 装配起来的运行时。
pub struct Runtime {
    config: RuntimeConfig,
    platform: Arc<dyn Platform>,
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    outlets: Vec<Arc<dyn Outlet>>,
    registry: Arc<AgentRegistry>,
    scheduler: Scheduler,

    /// 起来了没有。[`Runtime::start`] 幂等、[`Runtime::refresh`] 与
    /// [`Runtime::stop`] 没起来就直接返回，都看它。
    ///
    /// 写只在 `lifecycle` 锁内发生；原子只为让无锁的读（`status`、`refresh`）安全。
    started: AtomicBool,

    /// 启停的互斥锁，见模块文档「启停互斥」。
    ///
    /// 用 [`tokio::sync::Mutex`] 而不是标准库的：这把锁**必须**跨 await 持有——
    /// 它要罩住的正是「起出口」「跑首轮」这些 await 本身。
    lifecycle: Mutex<()>,
}

impl Runtime {
    /// `adapters` 的顺序决定报告里各 Agent 的顺序；`outlets` 的顺序决定启动顺序
    /// （停止时反序）。节奏参数在 [`RuntimeConfig`] 里，有生产默认值。
    pub fn new(
        config: RuntimeConfig,
        platform: Arc<dyn Platform>,
        store: Arc<dyn Store>,
        clock: Arc<dyn Clock>,
        adapters: Vec<Arc<dyn AgentAdapter>>,
        outlets: Vec<Arc<dyn Outlet>>,
    ) -> Self {
        let registry = Arc::new(AgentRegistry::new(
            adapters,
            Arc::clone(&platform),
            config.disabled_agents.clone(),
        ));
        let scheduler = Scheduler::new(SchedulerConfig {
            history: config.history,
            cadence: config.cadence,
            watch_debounce: config.watch_debounce,
            activity_sweep: config.activity_sweep,
            ..SchedulerConfig::new(
                Arc::clone(&registry),
                Arc::clone(&platform),
                Arc::clone(&store),
                Arc::clone(&clock),
                outlets.clone(),
                config.secret.clone(),
            )
        });
        Self {
            config,
            platform,
            store,
            clock,
            outlets,
            registry,
            scheduler,
            started: AtomicBool::new(false),
            lifecycle: Mutex::new(()),
        }
    }

    /// 本次运行的配置。
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    /// 平台端口：路径、环境、文件系统、进程。
    pub fn platform(&self) -> &Arc<dyn Platform> {
        &self.platform
    }

    /// 持久化端口。
    pub fn store(&self) -> &Arc<dyn Store> {
        &self.store
    }

    /// 时间与定时器端口。
    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// 报告与事件要发往的每个出口，顺序即启动顺序。
    pub fn outlets(&self) -> &[Arc<dyn Outlet>] {
        &self.outlets
    }

    /// 本次运行的 Agent 注册表。
    pub fn registry(&self) -> &Arc<AgentRegistry> {
        &self.registry
    }

    /// 本次运行的调度器。
    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    /// 设置本机低额度阈值，由宿主从持久化偏好恢复或在用户保存时调用。
    pub fn set_warning_quota_percent(&self, percent: u8) {
        self.scheduler.set_warning_quota_percent(percent);
    }

    /// 桌面设置按来源与账号覆盖低额度阈值。
    pub fn set_warning_rules(&self, rules: super::scheduler::QuotaWarningRules) {
        self.scheduler.set_warning_rules(rules);
    }

    /// 从持久化偏好恢复或更新当前账号的额度获取频率。
    pub fn set_quota_fetch_rules(
        &self,
        rules: super::scheduler::QuotaFetchRules,
        default_seconds: Option<u32>,
    ) {
        self.scheduler.set_quota_fetch_rules(rules, default_seconds);
    }

    /// 更新由宿主保存的全局额度获取偏好。
    pub fn set_quota_fetch_enabled(&self, enabled: bool) {
        self.scheduler.set_quota_fetch_enabled(enabled);
    }

    /// 本机告警与展示共用的额度阈值。
    pub fn quota_thresholds(&self) -> [f64; 2] {
        self.scheduler.quota_thresholds()
    }

    /// 启动：发上次的报告 → 探测 Agent 并回填窗口 → 起出口 → 两条线起跑。
    ///
    /// 某个出口起不来就整体起不来，错误原样返回，此时运行时仍然是「没起来」的状态。
    pub async fn start(&self) -> PortResult<()> {
        let _lifecycle = self.lifecycle.lock().await;
        if self.started.load(Ordering::Acquire) {
            return Ok(());
        }

        // 上次保留的报告先原样发一遍，客户端连上来立刻有东西看。出口此时还没
        // start：`publish` 是发送即忘，出口自己持有「最近一份报告」，等它 start
        // 之后补发给新连上的客户端。
        let retained = self.store.retained_report();
        if let Some(report) = &retained {
            self.scheduler.publish_retained_report(report.clone());
        }

        self.scheduler.refresh_agents().await;
        // 报告里的窗口是「上次成功值」：不回填的话重启后展示会先空一轮才追上。
        // 账号跟着窗口一起回填，否则报告会短暂处于「窗口带账号标识、账号列表为空」
        // 的状态，见 docs/12。
        if let Some(report) = &retained {
            self.scheduler
                .seed_retained_quotas(retained_quotas_by_vendor(report));
        }

        // 某个出口起不来（端口被占是最常见的）就整体起不来：把已经起来的那些按
        // 相反顺序收回去，再把错误交给调用方。不回滚的话，守护进程会带着半套出口
        // 停在那儿——端口占着，调度器却没跑。
        let mut started: Vec<&Arc<dyn Outlet>> = Vec::new();
        for outlet in &self.outlets {
            let context = OutletContext {
                config: self
                    .config
                    .outlet_config
                    .get(outlet.id())
                    .cloned()
                    .unwrap_or_default(),
                ..OutletContext::new(
                    self.config.server_id.clone(),
                    self.config.server_name.clone(),
                    self.config.token.clone(),
                    Arc::clone(&self.clock),
                )
            };
            match outlet.start(context).await {
                Ok(()) => started.push(outlet),
                Err(error) => {
                    for outlet in started.iter().rev() {
                        // 回滚路径上关不掉就算了：要往上报的是「为什么起不来」那个错误，
                        // 不是收拾现场时的第二个错误。
                        let _ = outlet.stop().await;
                    }
                    return Err(error);
                }
            }
        }

        // 出口全起来了才算「已启动」：中途失败或 panic 都不会留下一个
        // 「状态说在跑、调度器却没起」的运行时。
        self.started.store(true, Ordering::Release);
        self.scheduler.start().await;
        Ok(())
    }

    /// 强制刷新：活动线立刻读一轮，额度线所有 Agent 不受最小间隔约束。
    ///
    /// 没起来是空操作，也不排队。
    pub async fn refresh(&self) {
        if !self.started.load(Ordering::Acquire) {
            return;
        }
        self.scheduler.refresh().await;
    }

    /// 运行中热更新被禁用的厂商集合。
    ///
    /// 新禁用的厂商立即移出调度器并发布新报告；若有厂商重新启用且运行时已启动，
    /// 立刻触发一轮刷新以探测并启动对应采集。
    pub async fn set_disabled_agents(&self, disabled: BTreeSet<String>) {
        let previous = self.registry.disabled_vendors();
        if previous == disabled {
            return;
        }
        let re_enabled = previous.iter().any(|vendor| !disabled.contains(vendor));
        self.registry.set_disabled(disabled.clone());
        self.scheduler.sync_disabled(&disabled);
        if re_enabled && self.started.load(Ordering::Acquire) {
            self.scheduler.refresh().await;
        }
    }

    /// 全部已注册适配器的目录视图（含禁用项），供设置页展示与启停。
    pub fn catalog(&self) -> Vec<AgentCatalogEntry> {
        let capabilities = self.scheduler.detected_capabilities();
        let disabled = self.registry.disabled_vendors();
        self.registry
            .adapters()
            .iter()
            .map(|adapter| {
                let info = adapter.info();
                let caps = capabilities.get(&info.id).copied();
                AgentCatalogEntry {
                    vendor: info.id.clone(),
                    display_name: info.display_name.clone(),
                    detected: caps.is_some(),
                    enabled: !disabled.contains(&info.id),
                    has_quota: caps.is_some_and(|(quota, _)| quota),
                    has_activity: caps.is_some_and(|(_, activity)| activity),
                    supports_quota: adapter.supports_quota(),
                }
            })
            .collect()
    }

    /// 控制面要的只读快照：纯读内存，不做 IO、不读时钟、不触发采集。
    ///
    /// `agents` 按注册表的 adapter 顺序，禁用的厂商不出现；`detected` 来自调度器
    /// 当前的 Agent 表，即最近一次探测到的那些。
    pub fn status(&self) -> RuntimeStatus {
        let detected: BTreeSet<String> = self.scheduler.detected_vendors().into_iter().collect();
        let enabled: BTreeSet<String> = self.registry.enabled_vendors().into_iter().collect();
        let agents = self
            .registry
            .adapters()
            .iter()
            .map(|adapter| adapter.info())
            .filter(|info| enabled.contains(&info.id))
            .map(|info| AgentStatus {
                vendor: info.id.clone(),
                display_name: info.display_name.clone(),
                detected: detected.contains(&info.id),
            })
            .collect();
        RuntimeStatus {
            started: self.started.load(Ordering::Acquire),
            agents,
            quota_thresholds: self.quota_thresholds().to_vec(),
            stale_after_seconds: crate::domain::compact_summary::STALE_AFTER_SECONDS,
        }
    }

    /// 停止，顺序与 [`Runtime::start`] 相反：先停调度器（连同它的全部定时器），
    /// 再按相反顺序关出口。
    pub async fn stop(&self) {
        let _lifecycle = self.lifecycle.lock().await;
        if !self.started.load(Ordering::Acquire) {
            return;
        }
        self.started.store(false, Ordering::Release);
        self.scheduler.stop().await;
        for outlet in self.outlets.iter().rev() {
            let _ = outlet.stop().await;
        }
    }
}

/// 把一份报告里的额度现场按厂商分组，供启动时回填。
///
/// **窗口与它所属的账号一起取**，理由见 [`RetainedQuota`]：只取窗口会让回填后的
/// 报告出现「窗口带账号标识、账号列表为空」这种本不该存在的状态。
///
/// 报告里的窗口顺序在每个厂商内部保持不变（归一化时已经排过序）。厂商之间的顺序
/// 是 [`BTreeMap`] 的字典序：调用方 [`Scheduler::seed_retained_quotas`] 按 vendor
/// 查表填回去，厂商先后没有语义。
pub fn retained_quotas_by_vendor(report: &UsageReport) -> BTreeMap<String, RetainedQuota> {
    let mut by_vendor: BTreeMap<String, RetainedQuota> = BTreeMap::new();
    for window in &report.quotas {
        by_vendor
            .entry(window.vendor.clone())
            .or_insert_with(|| RetainedQuota {
                windows: Vec::new(),
                account: None,
            })
            .windows
            .push(window.clone());
    }
    // 账号照样按 vendor 配对；报告里有账号却没有窗口的厂商也占一格，
    // 回填后它的 `state.account` 才不会停在上一轮的值上。
    for account in &report.accounts {
        by_vendor
            .entry(account.vendor.clone())
            .or_insert_with(|| RetainedQuota {
                windows: Vec::new(),
                account: None,
            })
            .account = Some(account.clone());
    }
    by_vendor
}
