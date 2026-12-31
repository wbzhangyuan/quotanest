//! Registry：在本机把每个 adapter 探测一遍，为探测到的那些当场取好三项能力。
//!
//! 规则见 docs/05-server-architecture.md「实现顺序」第 4 步：`detect()` 返回
//! `Ok(None)` 或 `Err` 都只跳过这一个 Agent 并记一条 notice（前者
//! `NotInstalled`，后者 `EngineFailed` 带异常摘要），不影响别的 Agent。Scheduler
//! 每个额度周期前重新调一次 [`AgentRegistry::refresh`]，用户装了新客户端不用重启
//! 守护进程。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::Mutex;

use crate::domain::{QuotaError, QuotaErrorKind};
use crate::ports::{ActivityCapability, AgentAdapter, Platform, QuotaCapability};

/// 一个在本机探测到的 Agent：它的 adapter、安装信息，以及当场取好的三项能力。
///
/// 能力对象在这里长期持有：adapter 被要求不在 `detect()` 与能力之间保存 IO
/// 状态（见 docs/05 Agent 适配层），所以一次取好的能力可以一直用到下一次探测。
pub struct DetectedAgent {
    /// 探测出这份结果的 adapter。
    pub adapter: Arc<dyn AgentAdapter>,

    /// 本机的安装信息，能力工厂据此工作。
    pub installation: crate::domain::Installation,

    /// 读额度的能力；这个 Agent 报不了额度时为 `None`。
    pub quota: Option<Arc<dyn QuotaCapability>>,

    /// 读会话、回合与 token 的能力；这个 Agent 不留本地记录时为 `None`。
    pub activity: Option<Arc<dyn ActivityCapability>>,
}

impl DetectedAgent {
    /// 厂商 id，也就是 `AgentInfo.id`：报告、窗口 id、状态机都用它。
    pub fn vendor(&self) -> &str {
        &self.adapter.info().id
    }
}

impl std::fmt::Debug for DetectedAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetectedAgent")
            .field("vendor", &self.vendor())
            .field("installation", &self.installation)
            .field("quota", &self.quota.is_some())
            .field("activity", &self.activity.is_some())
            .finish()
    }
}

/// 把一组 adapter 在本机探测一遍。
pub struct AgentRegistry {
    /// 候选 adapter，顺序决定报告里各 Agent 切片的顺序，因而结果可复现。
    adapters: Vec<Arc<dyn AgentAdapter>>,

    /// 探测与各项能力共用的平台端口。
    platform: Arc<dyn Platform>,

    /// 被用户禁用的厂商 id。[`disabled`] 里的厂商既不探测也不记 notice：
    /// 用户在配置里关掉的 Agent 不是「没装」，是不想要。
    disabled: Mutex<BTreeSet<String>>,

    /// 与调度层一个口径：锁被毒化了也把数据取出来接着用——一次 panic 不该让
    /// Registry 从此探测不了。
    notices: Mutex<BTreeMap<String, QuotaError>>,
}

impl AgentRegistry {
    /// `disabled` 默认空集。
    pub fn new(
        adapters: Vec<Arc<dyn AgentAdapter>>,
        platform: Arc<dyn Platform>,
        disabled: BTreeSet<String>,
    ) -> Self {
        Self {
            adapters,
            platform,
            disabled: Mutex::new(disabled),
            notices: Mutex::new(BTreeMap::new()),
        }
    }

    /// 候选 adapter，按构造时给定的顺序。
    pub fn adapters(&self) -> &[Arc<dyn AgentAdapter>] {
        &self.adapters
    }

    /// 未被禁用的厂商 id，按 [`AgentRegistry::adapters`] 的顺序。
    pub fn enabled_vendors(&self) -> Vec<String> {
        let disabled = self.disabled_vendors();
        self.adapters
            .iter()
            .map(|adapter| adapter.info().id.clone())
            .filter(|vendor| !disabled.contains(vendor))
            .collect()
    }

    /// 当前被用户禁用的厂商集合。
    pub fn disabled_vendors(&self) -> BTreeSet<String> {
        self.disabled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 运行中热更新被禁用的厂商集合，并清理被禁用厂商的旧 notice。
    pub fn set_disabled(&self, next: BTreeSet<String>) {
        *self
            .disabled
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next.clone();
        self.notices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|vendor, _| !next.contains(vendor));
    }

    /// 最近一次 [`AgentRegistry::refresh`] 里没能用上的 Agent：厂商 id → 原因。
    ///
    /// 调用方（Scheduler）把它变成报告的 `notices` 一行：未装是 `NotInstalled`，
    /// 探测本身出错是 `EngineFailed`。每次 [`AgentRegistry::refresh`] 整体重算，
    /// 不累积历史。
    pub fn notices(&self) -> BTreeMap<String, QuotaError> {
        self.notices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 重新探测一遍。返回按 [`AgentRegistry::adapters`] 顺序排列的、探测到的 Agent。
    pub async fn refresh(&self) -> Vec<DetectedAgent> {
        let disabled = self.disabled_vendors();
        let mut detected = Vec::new();
        let mut notices = BTreeMap::new();
        for adapter in &self.adapters {
            let vendor = adapter.info().id.clone();
            if disabled.contains(&vendor) {
                continue;
            }
            // 能力工厂和 detect 一样是 adapter 的代码：某个 adapter 自己出错时，
            // 守护进程该少一个 Agent，而不是整台起不来。`detect` 的两种失败要
            // 分开记 notice；能力工厂只有一种失败（它们本身不区分「没装」）。
            match adapter.detect(&self.platform).await {
                Ok(None) => {
                    // 没装：记一条 notice 就跳过，别的 Agent 照常。
                    notices.insert(vendor, QuotaError::new(QuotaErrorKind::NotInstalled));
                }
                Ok(Some(installation)) => {
                    match capture_capabilities(adapter, &installation, &self.platform) {
                        Ok((quota, activity)) => detected.push(DetectedAgent {
                            adapter: Arc::clone(adapter),
                            installation,
                            quota,
                            activity,
                        }),
                        Err(error) => {
                            notices.insert(
                                vendor,
                                QuotaError::with_detail(QuotaErrorKind::EngineFailed, error),
                            );
                        }
                    }
                }
                Err(error) => {
                    // 探测本身出错：与「没装」分开记一条 EngineFailed，带异常摘要。
                    notices.insert(
                        vendor,
                        QuotaError::with_detail(QuotaErrorKind::EngineFailed, error.summary),
                    );
                }
            }
        }
        *self
            .notices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = notices;
        detected
    }
}

/// 一次取好的两项能力：额度、活动，顺序与 `AgentAdapter` 的两个工厂一致。
type Capabilities = (
    Option<Arc<dyn QuotaCapability>>,
    Option<Arc<dyn ActivityCapability>>,
);

/// 取两项能力。工厂是同步的普通函数调用，唯一的失败方式是 adapter 自己写崩，
/// 所以用 `std::panic::catch_unwind` 兜一次：两个工厂共用一次兜底，一个 panic
/// 就让这个 Agent 整体降级成一条 notice，不掀翻整台守护进程。
fn capture_capabilities(
    adapter: &Arc<dyn AgentAdapter>,
    installation: &crate::domain::Installation,
    platform: &Arc<dyn Platform>,
) -> Result<Capabilities, &'static str> {
    // `AssertUnwindSafe`：两个 trait 对象都是 `Send + Sync`，跨越 unwind 边界
    // 共享是安全的，只是编译器看不到，需要显式断言。
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        (
            adapter.quota(installation, platform),
            adapter.activity(installation, platform),
        )
    }));
    result.map_err(|_| "PanicInCapabilityFactory")
}

// 隐私理由（不是实现细节，是规则）：`PortError::summary` 是 `&'static str`，
// 没法把异常正文（可能夹带本机绝对路径，例如 `PathNotFound`、`ProcessStartFailed`
// 背后真正的 `toString()`）`format!` 进来。这里直接拿它当 `QuotaError::detail`，
// 不再另写一套 `errorSummary`：摘要会经 `QuotaError::detail` 进
// `UsageReport::notices` 发给客户端，是一条出境通道，只取类型名级别的摘要才不会
// 把「报告里没有完整路径字段」这条隐私保证从侧门漏掉；定位细节靠守护进程本地的
// 日志，不靠线协议。
