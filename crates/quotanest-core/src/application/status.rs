//! 控制面的只读快照：桌面壳每次打开弹窗都要问一遍「跑着没有、有哪些 Agent、告警阈值是多少」。
//!
//! 这里的类型**纯粹是内存状态的投影**：[`crate::application::Runtime::status`]
//! 不做 IO、不读时钟，也不触发任何采集，所以控制面可以随便调。
//!
//! 阈值一律从 [`crate::application::QUOTA_THRESHOLDS`] 取，不在这里另写一份常量：
//! 快照里的阈值必须和额度线真正用来判定告警的那份是同一个来源，否则界面上标出来的
//! 刻度与实际发通知的时机会各说各话。

use serde::{Deserialize, Serialize};

/// 运行时的一份只读快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeStatus {
    /// 出口起来了、调度器装配过没有。
    pub started: bool,

    /// 本次运行关心的 Agent，顺序与注册表的 adapter 顺序一致。
    /// 用户禁用的厂商不在这里——禁用不是「没装」，界面上也不该出现。
    pub agents: Vec<AgentStatus>,

    /// 额度告警的阈值表，与额度线判定用的是同一份。
    pub quota_thresholds: Vec<f64>,

    /// 读数多少秒没更新算过期；来自 `domain::compact_summary::STALE_AFTER_SECONDS`，
    /// 前端拿它与自己的「现在」比较，不另写常量。
    pub stale_after_seconds: u64,
}

/// 快照里的一个 Agent。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatus {
    /// 厂商 id，也就是 `AgentInfo::id`，报告里各处的 vendor 值。
    pub vendor: String,

    /// 展示名，也就是 `AgentInfo::display_name`。
    pub display_name: String,

    /// 最近一次探测有没有找到它。没探测过、探测失败、本机没装都是 `false`。
    pub detected: bool,
}

/// 全部已注册适配器的静态与运行态目录项（含用户已停用的来源），供来源管理界面使用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCatalogEntry {
    /// 厂商 id，也就是 `AgentInfo::id`。
    pub vendor: String,

    /// 展示名，也就是 `AgentInfo::display_name`。
    pub display_name: String,

    /// 最近一次探测有没有在本机发现该来源。
    pub detected: bool,

    /// 是否已启用采集与展示（不在 `disabled_agents` 中为 `true`）。
    pub enabled: bool,

    /// 本机当前已探测实例是否具备额度查询能力。
    pub has_quota: bool,

    /// 本机当前已探测实例是否具备本地活动/Token 采集能力。
    pub has_activity: bool,

    /// 适配器本身是否支持查询套餐额度。
    pub supports_quota: bool,
}
