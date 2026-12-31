//! 控制面类型在前端那一侧的镜像。
//!
//! core 的 [`quotanest_core::application::RuntimeStatus`] 不认识 ts-rs
//! （core 只依赖 protocol，再往外的东西一概不引），所以这里为它做一份**镜像**，
//! 由镜像负责导出 TypeScript。镜像唯一的职责是「和 core 的 serde 输出逐字段对齐」：
//!
//! * core 侧的键名来自 `#[serde(rename_all = "camelCase")]`；
//! * 镜像侧的 TS 字段名来自 `#[ts(rename_all = "camelCase")]`。
//!
//! 两套改名规则各走各的，改了一边忘了另一边就会悄悄走样——`tests/ts_export.rs`
//! 里有一条用例把 core 那份的 JSON 键集合与镜像导出的 TS 字段名对起来，防的就是这个。
//!
//! 导出落在仓库根的 `protocol/ts/`，与 protocol 自己导出的模型同一个目录，
//! 前端只从那一个目录取类型。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use quotanest_core::application::{
    AgentCatalogEntry as CoreAgentCatalogEntry, AgentStatus as CoreAgentStatus, QUOTA_THRESHOLDS,
    RuntimeStatus as CoreRuntimeStatus,
};
use quotanest_core::domain::compact_summary::{STALE_AFTER_SECONDS, current_account_quotas};
use quotanest_protocol::models::{QuotaWindow, TokenBucket, UsageReport};
use serde::{Deserialize, Serialize};
use ts_rs::{Config, ExportError, TS};

/// 前端收到的报告：原报告加一份 core 派生的「当前账号的额度窗口」。
///
/// 弹窗与主界面画哪些窗口，判定只在 core 的 `current_account_quotas` 做一次；
/// 前端按 vendor 取列表，不再自己按 `accountKey` 分组。`report` 事件与
/// `report_snapshot` 命令都给这一份。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DesktopReport {
    pub report: UsageReport,

    /// 按 vendor 分组的当前账号窗口；报告里出现过的 vendor 都有一项，可能是空数组。
    pub current_quotas: BTreeMap<String, Vec<QuotaWindow>>,
    /// core 判定的可用菜单栏周期；空数组表示额度信息待获取。
    pub menu_bar_quota_options: BTreeMap<String, Vec<MenuBarQuotaPeriod>>,
}

impl DesktopReport {
    pub fn from_report(report: &UsageReport) -> Self {
        let vendors: BTreeSet<&str> = report
            .accounts
            .iter()
            .map(|a| a.vendor.as_str())
            .chain(report.quotas.iter().map(|q| q.vendor.as_str()))
            .collect();
        let current_quotas = vendors
            .into_iter()
            .map(|vendor| {
                let windows = current_account_quotas(report, vendor)
                    .into_iter()
                    .cloned()
                    .collect();
                (vendor.to_string(), windows)
            })
            .collect();
        Self {
            report: report.clone(),
            current_quotas,
            menu_bar_quota_options: ["codex", "claude", "antigravity"]
                .into_iter()
                .map(|vendor| {
                    (
                        vendor.to_string(),
                        menu_bar_quota_options(Some(report), vendor),
                    )
                })
                .collect(),
        }
    }
}

/// 将 core 的周期可用性映射为桌面设置枚举；保存校验与报告共用。
pub fn menu_bar_quota_options(
    report: Option<&UsageReport>,
    vendor: &str,
) -> Vec<MenuBarQuotaPeriod> {
    let Some(report) = report else {
        return vec![];
    };
    let (short, weekly) =
        quotanest_core::domain::compact_summary::menu_quota_availability(report, vendor);
    [
        (short, MenuBarQuotaPeriod::FiveHour),
        (weekly, MenuBarQuotaPeriod::Weekly),
    ]
    .into_iter()
    .filter_map(|(available, period)| available.then_some(period))
    .collect()
}

/// `usage_history` 命令的返回：存档修订号没变时不带桶，省一次序列化与 IPC 负载。
///
/// 见 docs/18「历史查询的刷新规则」：前端把上次收到的 `revision` 原样传回，
/// 命令按同一个令牌判断存档有没有变过，不靠报告到达或时钟重查。`revision` 是
/// 字符串令牌（`SqliteStore::usage_revision` 的 `"<data_version>.<计数>"`），
/// 只做相等比较，不排序、不做算术——64 位整数当 JS `number` 传会在
/// `data_version` 较大时被取整（O-41）。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum UsageHistoryResponse {
    /// 修订号与前端已知的一致：账本没变，桶没有被重新读取。
    Unchanged {
        /// 与前端传入的 `knownRevision` 相同的那个令牌。
        revision: String,
    },
    /// 修订号变了（或前端没传 `knownRevision`）：带上区间内左闭右开的桶。
    Changed {
        /// 读取时的最新修订号令牌，前端下次查询原样传回。
        revision: String,
        /// 区间内的桶，范围校验与过滤已在 core 完成。
        buckets: Vec<TokenBucket>,
    },
}

/// 柱图沿用历史查询的修订号协议，仅在变化时汇总账本。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum UsageHistogramResponse {
    Unchanged { revision: String },
    Changed { revision: String, totals: Vec<u64> },
}

pub fn resolve_usage_histogram(
    known_revision: Option<&str>,
    revision: String,
    read_totals: impl FnOnce() -> Vec<u64>,
) -> UsageHistogramResponse {
    if known_revision == Some(revision.as_str()) {
        UsageHistogramResponse::Unchanged { revision }
    } else {
        UsageHistogramResponse::Changed {
            revision,
            totals: read_totals(),
        }
    }
}

/// `known_revision` 超过这个长度就当没传：它来自前端，是一次跨 IPC 边界的
/// 字符串比较，真实令牌远短于此，异常长串没有理由拿去比较或往下传。
pub const MAX_KNOWN_REVISION_LEN: usize = 64;

/// 信任边界：把前端传来的 `known_revision` 裁成「合法长度或没传」。超长串按未传
/// 处理，不报错、不参与比较，调用方（`commands::usage_history`）在读桶之前先过
/// 这一遍，别让原始大串流进 [`resolve_usage_history`] 的比较逻辑。
pub fn sanitize_known_revision(known_revision: Option<String>) -> Option<String> {
    known_revision.filter(|value| value.len() <= MAX_KNOWN_REVISION_LEN)
}

/// `usage_history` 命令的比对逻辑：已知修订号令牌与当前一致就是 `Unchanged`，
/// 不读桶；否则调用 `read_buckets` 取一次桶。不依赖 `AppHandle` 的纯函数，
/// 方便单测——`read_buckets` 是闭包，测试能断言它有没有被调用过。用例见
/// `tests/usage_history_resolution.rs`（放集成测试而不是本文件内的
/// 测试条件编译：桌面壳的平台判断只准出现在 `platform.rs`）。
pub fn resolve_usage_history(
    known_revision: Option<&str>,
    revision: String,
    read_buckets: impl FnOnce() -> Vec<TokenBucket>,
) -> UsageHistoryResponse {
    if known_revision == Some(revision.as_str()) {
        return UsageHistoryResponse::Unchanged { revision };
    }
    UsageHistoryResponse::Changed {
        revision,
        buckets: read_buckets(),
    }
}

/// 弹窗每次打开要问的一整份状态：运行时的快照，加一个主客户端名。
///
/// 名字不在 [`RuntimeStatus`] 里是因为它不属于运行时——它来自装配选项，
/// 由出口在 `start` 时从上下文记下来。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DesktopStatus {
    /// 运行时的只读快照。
    pub runtime: RuntimeStatus,

    /// 展示给用户看的主客户端名，用于主界面的设备筛选与设备信息。
    /// 出口 `start` 之前是空串。
    pub server_name: String,

    /// 全部内置适配器的探测与启停目录，供来源管理与动态显示开关使用。
    #[serde(default)]
    pub sources: Vec<AgentSourceStatus>,
}

impl DesktopStatus {
    /// 装配或启动失败时的那一份：什么都没起来，阈值仍然给出去，
    /// 免得前端为「还没连上」另写一套兜底常量。
    pub fn not_started() -> Self {
        Self {
            runtime: RuntimeStatus {
                started: false,
                agents: Vec::new(),
                quota_thresholds: QUOTA_THRESHOLDS.to_vec(),
                stale_after_seconds: STALE_AFTER_SECONDS,
            },
            server_name: String::new(),
            sources: Vec::new(),
        }
    }
}

/// 全部内置 AI 来源的探测与能力快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AgentSourceStatus {
    pub vendor: String,
    pub display_name: String,
    pub detected: bool,
    pub enabled: bool,
    pub has_quota: bool,
    pub has_activity: bool,
    pub supports_quota: bool,
}

impl From<CoreAgentCatalogEntry> for AgentSourceStatus {
    fn from(entry: CoreAgentCatalogEntry) -> Self {
        Self {
            vendor: entry.vendor,
            display_name: entry.display_name,
            detected: entry.detected,
            enabled: entry.enabled,
            has_quota: entry.has_quota,
            has_activity: entry.has_activity,
            supports_quota: entry.supports_quota,
        }
    }
}

/// [`quotanest_core::application::RuntimeStatus`] 的镜像，字段一一对应。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct RuntimeStatus {
    /// 出口起来了、调度器装配过没有。
    pub started: bool,

    /// 本次运行关心的 Agent，顺序与注册表一致；用户禁用的厂商不在其中。
    pub agents: Vec<AgentStatus>,

    /// 额度告警的阈值表，与额度线判定用的是同一份。
    pub quota_thresholds: Vec<f64>,

    /// 读数多少秒没更新算过期；前端与自己的「现在」比较，不另写常量。
    pub stale_after_seconds: u64,
}

/// [`quotanest_core::application::AgentStatus`] 的镜像，字段一一对应。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AgentStatus {
    /// 厂商 id，也就是报告里各处的 vendor 值。
    pub vendor: String,

    /// 展示名，例如 “Claude Code”。报告里只有 vendor，展示名只能从这里来。
    pub display_name: String,

    /// 最近一次探测有没有找到它。
    pub detected: bool,
}

impl From<CoreRuntimeStatus> for RuntimeStatus {
    fn from(status: CoreRuntimeStatus) -> Self {
        Self {
            started: status.started,
            agents: status.agents.into_iter().map(AgentStatus::from).collect(),
            quota_thresholds: status.quota_thresholds,
            stale_after_seconds: status.stale_after_seconds,
        }
    }
}

impl From<CoreAgentStatus> for AgentStatus {
    fn from(status: CoreAgentStatus) -> Self {
        Self {
            vendor: status.vendor,
            display_name: status.display_name,
            detected: status.detected,
        }
    }
}

/// 已入账完整响应的会话估算样本，按 15 分钟、来源和模型汇总。
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct UsageSpeedBucket {
    pub start: String,
    pub vendor: String,
    pub model: String,
    pub output: u64,
    pub duration_ms: u64,
    pub samples: u64,
}

/// 把状态、桌面设置及其依赖类型导出成 TypeScript。
///
/// 口径与 `quotanest-protocol` 的 `export-schema` 一致：大整数映射成 `number`
/// （线上是 JSON number，`JSON.parse` 给出的也是 number）。导出是幂等的，
/// 内容没变时写回去的字节一样。
pub fn export_typescript(out_dir: &Path) -> Result<(), ExportError> {
    let config = Config::new().with_large_int("number").with_out_dir(out_dir);
    <crate::diagnostics::Check as TS>::export_all(&config)?;
    <DesktopSettings as TS>::export_all(&config)?;
    <UsageSpeedBucket as TS>::export_all(&config)?;
    <DesktopReport as TS>::export_all(&config)?;
    <DesktopStatus as TS>::export_all(&config)?;
    <UsageHistogramResponse as TS>::export_all(&config)?;
    <CalendarSnapshot as TS>::export_all(&config)?;
    <NotchSnapshot as TS>::export_all(&config)?;
    <NotificationStatus as TS>::export_all(&config)?;
    <NotificationRequest as TS>::export_all(&config)?;
    <NotificationDispatchResult as TS>::export_all(&config)?;
    <crate::pomodoro::PomodoroSnapshot as TS>::export_all(&config)?;
    <crate::pomodoro::PomodoroAction as TS>::export_all(&config)?;
    <crate::annual_summary::UsageAnnualResponse as TS>::export_all(&config)?;
    <crate::lan_peers::LanPeerInfo as TS>::export_all(&config)?;
    <crate::lan_peers::LanPeerUpsert as TS>::export_all(&config)?;
    <crate::lan_peers::LanPeerProbeResult as TS>::export_all(&config)?;
    <UsageHistoryResponse as TS>::export_all(&config)
}

/// 兼容原有列布局的项目间距默认值。
pub const DEFAULT_MENU_BAR_ITEM_SPACING: u8 = 12;

/// 仅包含用户可修改的桌面偏好，与采集配置分开存储。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DesktopPreferences {
    // 宿主全局预警通知开关与默认冷却；旧偏好兼容沿用原键名。
    pub message_push_enabled: bool,
    pub message_push_interval_minutes: u32,
    /// 宿主预警通知通道与插件静音偏好；旧配置缺字段时默认开启本机系统通知。
    #[serde(default)]
    pub notifications: NotificationPreferences,
    // 本机低额度告警与颜色共用的剩余百分比阈值。
    pub warning_quota_percent: u8,
    // 本机来源与当前账号的显示和预警覆盖规则。
    pub display_rules: Vec<DisplayRule>,
    // null 跟随系统；否则为 IANA 地区时区。
    pub time_zone: Option<String>,
    pub menu_bar_summary: bool,
    pub menu_bar_quota_period: MenuBarQuotaPeriod,
    // 旧设置没有分项周期时，两个厂商均继承原通用周期。
    pub menu_bar_quota_periods: Option<MenuBarQuotaPeriods>,
    pub menu_bar_items: MenuBarItems,
    pub menu_bar_system_items: SystemMonitorItems,
    pub menu_bar_network_lengths: MenuBarNetworkLengths,
    // 原生项目间留白；按平台绘制比例缩放，旧偏好保持已有列起点。
    pub menu_bar_item_spacing: u8,
    // 旧文件缺字段时由读取入口继承旧显示选择，此后独立保存。
    #[serde(default)]
    pub popover_items: Option<PopoverItems>,
    /// 主界面按工具筛选显示的来源开关；旧文件缺字段时默认全部开启。
    #[serde(default)]
    pub dashboard_items: DashboardItems,
    pub quota_fetch_enabled: bool,
    /// 用户手动停用的 Agent 来源 id 列表；空表示全部检测到的来源均自动启用。
    #[serde(default)]
    pub disabled_agents: Vec<String>,
    pub notch: NotchPreferences,
    pub calendar: CalendarPreferences,
    pub widgets: BTreeMap<String, WidgetPreferences>,
    // 沿用摘要位编号。未保存过排序时使用平台原有顺序。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub menu_bar_order: Option<Vec<usize>>,
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            quota_fetch_enabled: true,
            message_push_enabled: false,
            message_push_interval_minutes: 5,
            notifications: NotificationPreferences::default(),
            warning_quota_percent: 20,
            display_rules: Vec::new(),
            time_zone: None,
            menu_bar_summary: false,
            menu_bar_quota_period: MenuBarQuotaPeriod::default(),
            menu_bar_quota_periods: None,
            menu_bar_items: MenuBarItems::default(),
            menu_bar_system_items: SystemMonitorItems::default(),
            menu_bar_network_lengths: MenuBarNetworkLengths::default(),
            menu_bar_item_spacing: DEFAULT_MENU_BAR_ITEM_SPACING,
            menu_bar_order: None,
            popover_items: Some(PopoverItems::default()),
            dashboard_items: DashboardItems::default(),
            disabled_agents: Vec::new(),
            notch: NotchPreferences::default(),
            calendar: CalendarPreferences::default(),
            widgets: BTreeMap::new(),
        }
    }
}

/// 网速数值的字符预算，包含小数点，不包含单位。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct MenuBarNetworkLengths {
    pub upload: u8,
    pub download: u8,
}

impl Default for MenuBarNetworkLengths {
    fn default() -> Self {
        Self {
            upload: 3,
            download: 3,
        }
    }
}

/// 星期取值与公历一致：周日为 0，周一至周六为 1 至 6。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct CalendarPreferences {
    pub week_start: u8,
    pub highlighted_weekdays: Vec<u8>,
    pub show_lunar: bool,
    pub show_festivals: bool,
    pub show_workdays: bool,
    pub show_official_holidays: bool,
    pub work_schedule: CalendarWorkSchedule,
    pub custom_rest_weekdays: Vec<u8>,
    pub big_week_start: Option<String>,
}

impl Default for CalendarPreferences {
    fn default() -> Self {
        Self {
            week_start: 1,
            highlighted_weekdays: Vec::new(),
            show_lunar: false,
            show_festivals: false,
            show_workdays: false,
            show_official_holidays: false,
            work_schedule: CalendarWorkSchedule::default(),
            custom_rest_weekdays: vec![6, 0],
            big_week_start: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum CalendarWorkSchedule {
    Single,
    #[default]
    Double,
    Alternating,
    Custom,
}

/// 隐藏刘海及对应的应用行为；屏幕是否隐藏以 macOS 当前模式为准。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotchPreferences {
    pub always_hide: bool,
    pub double_click_hide: bool,
    pub window_always_on_top: bool,
    pub show_menu_bar_icon: bool,
    // null 保留原有“普通窗口可见时显示”的 Dock 行为。
    pub show_dock_icon: Option<bool>,
    pub launch_at_login: bool,
    pub show_window_on_launch: bool,
}

impl Default for NotchPreferences {
    fn default() -> Self {
        Self {
            always_hide: false,
            double_click_hide: false,
            window_always_on_top: false,
            show_menu_bar_icon: true,
            show_dock_icon: None,
            launch_at_login: false,
            show_window_on_launch: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotchSnapshot {
    pub platform_supported: bool,
    pub supported: bool,
    pub hidden: bool,
    pub can_switch: bool,
    pub display_name: String,
    pub current_mode: String,
    pub target_mode: Option<String>,
    pub launch_at_login: bool,
    pub login_requires_approval: bool,
    pub error: Option<String>,
}

/// 一条设置规则；设备固定为本机，账号键只用于匹配当前账号。
///
/// `email` 是建规则时那个账号的登录邮箱，只作显示名：仓库不记录用量的账号归属，
/// 历史账号离开报告后只能靠它认出来。与 `accounts[].email` 同属隐私例外，只存本机偏好，
/// 不进线协议。旧偏好缺这个字段时读成 None。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DisplayRule {
    pub vendor: String,
    pub account_key: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    pub menu_bar: bool,
    pub popover: bool,
    pub text_warning: bool,
    pub message_push: bool,
    pub warning_percent: u8,
    // null 或旧偏好缺字段时沿用全局推送频率；有值时仅覆盖本行。
    #[serde(default)]
    pub message_push_interval_minutes: Option<u32>,
    // 秒数为空时使用默认 60 秒；只作用于当前来源和账号的额度读取。
    #[serde(default)]
    pub quota_fetch_interval_seconds: Option<u32>,
}

/// 每种原生组件独立保存选择；账号 key 仅经桌面 IPC 传递。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct WidgetPreferences {
    pub vendor: String,
    pub account_key: Option<String>,
    pub quota_model: Option<String>,
    pub token_model: Option<String>,
}

impl Default for WidgetPreferences {
    fn default() -> Self {
        Self {
            vendor: "codex".into(),
            account_key: None,
            quota_model: None,
            token_model: None,
        }
    }
}

impl DesktopPreferences {
    pub fn quota_periods(&self) -> MenuBarQuotaPeriods {
        self.menu_bar_quota_periods.unwrap_or(MenuBarQuotaPeriods {
            codex: self.menu_bar_quota_period,
            claude: self.menu_bar_quota_period,
            antigravity: MenuBarQuotaPeriod::default(),
        })
    }
}

/// 各厂商的菜单栏额度周期独立保存。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct MenuBarQuotaPeriods {
    pub codex: MenuBarQuotaPeriod,
    pub claude: MenuBarQuotaPeriod,
    #[serde(default)]
    pub antigravity: MenuBarQuotaPeriod,
}

/// 菜单栏通用额度的展示周期；默认保持原有 5 小时优先行为。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum MenuBarQuotaPeriod {
    #[default]
    FiveHour,
    Weekly,
}

/// 原有三项默认启用，Fable 和 Antigravity 默认关闭；旧设置缺失字段时同样适用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct MenuBarItems {
    pub codex: bool,
    pub claude: bool,
    pub claude_fable: bool,
    pub antigravity: bool,
    pub today_tokens: bool,
}

impl Default for MenuBarItems {
    fn default() -> Self {
        Self {
            codex: true,
            claude: true,
            claude_fable: false,
            antigravity: false,
            today_tokens: true,
        }
    }
}

impl MenuBarItems {
    /// 低四位依次对应 Codex、Claude、今日 Token、Fable，第 9 位（从 0 开始）对应 Antigravity。
    pub fn mask(&self) -> u16 {
        u16::from(self.codex)
            | (u16::from(self.claude) << 1)
            | (u16::from(self.today_tokens) << 2)
            | (u16::from(self.claude_fable) << 3)
            | (u16::from(self.antigravity) << 9)
    }
}

/// 系统指标默认关闭；不进入厂商、弹窗或小组件的选择。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct SystemMonitorItems {
    pub cpu: bool,
    pub gpu: bool,
    pub ram: bool,
    pub disk: bool,
    pub upload: bool,
    pub download: bool,
}

impl SystemMonitorItems {
    pub fn selection(self) -> quotanest_core::domain::system_monitor::SystemSelection {
        quotanest_core::domain::system_monitor::SystemSelection {
            cpu: self.cpu,
            gpu: self.gpu,
            ram: self.ram,
            disk: self.disk,
            upload: self.upload,
            download: self.download,
        }
    }
    /// 系统绘制使用第 4–8 位和第 10 位，保留原有额度摘要位。
    pub fn mask(self) -> u16 {
        (u16::from(self.cpu) << 4)
            | (u16::from(self.gpu) << 5)
            | (u16::from(self.ram) << 6)
            | (u16::from(self.upload) << 7)
            | (u16::from(self.download) << 8)
            | (u16::from(self.disk) << 10)
    }
}

/// 弹窗分项显示；不包含菜单栏额度周期。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PopoverItems {
    pub codex: bool,
    pub claude: bool,
    pub claude_fable: bool,
    pub antigravity: bool,
    pub today_tokens: bool,
    pub calendar: bool,
    pub pomodoro: bool,
    /// 其余动态来源的弹窗显示覆盖；缺键表示默认开启。
    #[serde(default)]
    pub vendors: BTreeMap<String, bool>,
}

impl Default for PopoverItems {
    fn default() -> Self {
        Self {
            codex: true,
            claude: true,
            claude_fable: true,
            antigravity: true,
            today_tokens: true,
            calendar: true,
            pomodoro: true,
            vendors: BTreeMap::new(),
        }
    }
}

/// 主界面按工具筛选显示的来源开关；默认全部开启，关闭只影响主界面展示，不停止后台采集。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DashboardItems {
    pub codex: bool,
    pub claude: bool,
    pub antigravity: bool,
    /// 其余动态来源的主界面显示覆盖；缺键表示默认开启。
    #[serde(default)]
    pub vendors: BTreeMap<String, bool>,
}

impl Default for DashboardItems {
    fn default() -> Self {
        Self {
            codex: true,
            claude: true,
            antigravity: true,
            vendors: BTreeMap::new(),
        }
    }
}

/// 日历只通过本机命令返回，不进入采集报告、账本或网络出口。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum CalendarAccess {
    NotDetermined,
    Authorized,
    Denied,
    Restricted,
    WriteOnly,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub calendar: String,
    pub location: String,
    pub start: f64,
    pub end: f64,
    pub all_day: bool,
    pub start_day: String,
    pub end_day: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct CalendarSnapshot {
    pub access: CalendarAccess,
    pub events: Vec<CalendarEvent>,
    pub error: Option<String>,
    pub truncated: bool,
}

/// 宿主预警通知通道与静音偏好；总开关与默认冷却沿用顶层兼容字段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(default, rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationPreferences {
    /// 是否启用本机系统通知通道。
    pub native_enabled: bool,
    /// 被用户单独静音的插件 ID 列表。
    pub muted_plugins: Vec<String>,
}

impl Default for NotificationPreferences {
    fn default() -> Self {
        Self {
            native_enabled: true,
            muted_plugins: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum NotificationAccess {
    Authorized,
    NotDetermined,
    Denied,
    Provisional,
    Unsupported,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum NotificationSeverity {
    Info,
    #[default]
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationChannelInfo {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationRecord {
    pub id: String,
    pub source: String,
    pub title: String,
    pub body: String,
    pub severity: NotificationSeverity,
    pub delivered: bool,
    pub reason: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationStatus {
    pub enabled: bool,
    pub default_interval_minutes: u32,
    pub native_enabled: bool,
    pub platform_supported: bool,
    pub access: NotificationAccess,
    pub muted_plugins: Vec<String>,
    pub channels: Vec<NotificationChannelInfo>,
    pub recent: Vec<NotificationRecord>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationRequest {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub severity: NotificationSeverity,
    #[serde(default)]
    pub dedupe_key: Option<String>,
    #[serde(default)]
    pub cooldown_minutes: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct NotificationDispatchResult {
    pub delivered: bool,
    pub suppressed: bool,
    pub reason: Option<String>,
}

/// 设置页快照；平台支持与桥接错误由宿主填写，不写入偏好文件。
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DesktopSettings {
    pub preferences: DesktopPreferences,
    pub menu_bar_supported: bool,
    pub widget_bridge_error: Option<String>,
    /// 启动时偏好文件坏了或读不到的原因；有值表示当前用的是默认值。
    pub preferences_error: Option<String>,
}
