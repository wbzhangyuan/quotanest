//! 额度的原始读数：adapter 跑引擎或调 API 拿到什么就是什么，
//! 还没有经过领域层归一化成 `QuotaWindow`。
//!
//! 归一化（夹百分比、生成窗口 id 与展示名、HMAC 账号标识、排序）在
//! [`super::quota_normalizer`] 里做，本文件只描述「读到的东西」。

use std::fmt;

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_protocol::QuotaWindow;
use serde::{Deserialize, Serialize};

/// 模型已用占比拆分的 `model_family` 约定前缀（例如 `"usage-share:gemini-4-neon"`）。
///
/// 这类窗口表示某模型在当前已用共享池中的占比（`used_percent` 即占比，而非独立剩余上限），
/// 不参与低额度告警、历史燃速采样，也不参与菜单栏或小组件的主窗口选择。
pub const USAGE_SHARE_MODEL_FAMILY_PREFIX: &str = "usage-share:";

/// 判断 `model_family` 是否表示模型已用占比拆分而非独立额度上限。
pub fn is_usage_share_model_family(model_family: Option<&str>) -> bool {
    model_family.is_some_and(|family| family.starts_with(USAGE_SHARE_MODEL_FAMILY_PREFIX))
}

/// 判断一个归一化后的 [`QuotaWindow`] 是否为模型已用占比拆分行。
pub fn is_usage_share_window(window: &QuotaWindow) -> bool {
    is_usage_share_model_family(window.model_family.as_deref())
}

/// 一次 `QuotaCapability::read()` 失败的原因。
///
/// 面向用户的文案由领域层根据这个枚举生成，adapter 永远不产出文案。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuotaErrorKind {
    /// 这个 Agent 没装在本机上。
    NotInstalled,

    /// 装了但没登录，读不到账号维度的额度。
    NotLoggedIn,

    /// 登录了但该套餐不提供额度信息（例如按量计费）。
    NoPlanQuota,

    /// 调用 adapter 自己的引擎（子进程、API）时失败。
    EngineFailed,

    /// 读取超时。
    Timeout,
}

impl QuotaErrorKind {
    /// 枚举值的稳定名字（`notInstalled`、`notLoggedIn`、`noPlanQuota`、
    /// `engineFailed`、`timeout`）。诊断文本与 notice 里出现的就是它，
    /// 改名等于改用户看得见的输出。
    pub fn name(self) -> &'static str {
        match self {
            Self::NotInstalled => "notInstalled",
            Self::NotLoggedIn => "notLoggedIn",
            Self::NoPlanQuota => "noPlanQuota",
            Self::EngineFailed => "engineFailed",
            Self::Timeout => "timeout",
        }
    }
}

/// 额度读取失败时报出来的错误。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QuotaError {
    /// 失败分类，用户可见文案由领域层据此生成。
    pub kind: QuotaErrorKind,

    /// 诊断用的补充说明，未知时为 `None`。不直接展示给用户。
    pub detail: Option<String>,
}

impl QuotaError {
    /// 只有分类、没有补充说明。
    pub fn new(kind: QuotaErrorKind) -> Self {
        Self { kind, detail: None }
    }

    /// 带补充说明。`detail` 会进 `UsageReport::notices`，是一条出境通道，
    /// 别往里塞绝对路径。
    pub fn with_detail(kind: QuotaErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: Some(detail.into()),
        }
    }
}

impl fmt::Display for QuotaError {
    /// 形状：`QuotaError(timeout)` 或 `QuotaError(timeout: took too long)`。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            None => write!(f, "QuotaError({})", self.kind.name()),
            Some(detail) => write!(f, "QuotaError({}: {detail})", self.kind.name()),
        }
    }
}

impl std::error::Error for QuotaError {}

/// 一个窗口覆盖哪些模型，即窗口的「作用域」。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct QuotaScope {
    /// 作用域的模型家族小写名；覆盖全部模型时为 `None`。
    pub model_family: Option<String>,

    /// 模型的展示名；未知时为 `None`。
    pub model_display_name: Option<String>,
}

impl QuotaScope {
    /// 覆盖全部模型的作用域。
    pub const fn all() -> Self {
        Self {
            model_family: None,
            model_display_name: None,
        }
    }

    /// 只覆盖某个模型家族的作用域。
    ///
    /// `family` 是小写的家族名（如 `opus`），`display_name` 是展示用的名字
    /// （如 `Opus`），没有时归一化会退回用 `family` 做展示。
    pub fn model(family: impl Into<String>, display_name: Option<String>) -> Self {
        Self {
            model_family: Some(family.into()),
            model_display_name: display_name,
        }
    }
}

/// adapter 读到的单个窗口，未经任何加工。
///
/// 归一化（把 [`RawWindow::used_percent`] 夹进 0 到 100、算剩余百分比）稍后在领域层做。
#[derive(Debug, Clone, PartialEq)]
pub struct RawWindow {
    /// adapter 自己给这个窗口起的 id，例如 'five_hour'、'seven_day'、'primary'。
    ///
    /// 归一化后会加上厂商前缀变成 `<vendor>:<id>`。
    pub id: String,

    /// 已用百分比。可能落在 0 到 100 之外，由领域层夹住。
    pub used_percent: f64,

    /// 该窗口的重置时间；未知时为 `None`。时间过了不代表已经重置。
    pub resets_at: Option<DateTime<Utc>>,

    /// 窗口长度（如 5 小时、7 天）；未知时为 `None`。
    pub window_duration: Option<TimeDelta>,

    /// 该窗口覆盖哪些模型，默认全部模型。
    pub scope: QuotaScope,
}

impl RawWindow {
    /// 只有 `id` 与 `used_percent` 是必填；其余字段 adapter 读不到时留空，
    /// 要填就用 `..RawWindow::new(..)` 的结构体更新语法补。
    pub fn new(id: impl Into<String>, used_percent: f64) -> Self {
        Self {
            id: id.into(),
            used_percent,
            resets_at: None,
            window_duration: None,
            scope: QuotaScope::all(),
        }
    }
}

/// 一次 `QuotaCapability::read()` 调用产出的全部内容。
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaReading {
    /// 观测时间。由调用方传入（领域层不读时钟），归一化时按 UTC 处理。
    pub observed_at: DateTime<Utc>,

    /// 本次读到的全部原始窗口。
    pub windows: Vec<RawWindow>,

    /// 厂商的套餐名，例如 'max_5x'、'plus'；未知时为 `None`。
    pub plan: Option<String>,

    /// 账号的**原始**标识（HMAC 之前），adapter 没给时为 `None`。
    ///
    /// 领域层会用服务端密钥把它 HMAC 成 `QuotaWindow::account_key` 再交给任何
    /// 出口模型；这个原始值不会出现在报告里。名字刻意与 `account_key` 区分开，
    /// 避免把「HMAC 前」和「HMAC 后」搞混。
    pub account_id: Option<String>,

    /// 账号的登录邮箱，adapter 没给时为 `None`。
    ///
    /// 它**原样**进 `AccountInfo::email`，不做 HMAC、不改大小写；账号标识仍只对
    /// `account_id` 做 HMAC，两者互不影响。邮箱是隐私规则的有意例外，上送前要裁定。
    pub account_email: Option<String>,
}

impl QuotaReading {
    /// 只有观测时间是必填，其余字段读不到时留空。
    pub fn new(observed_at: DateTime<Utc>) -> Self {
        Self {
            observed_at,
            windows: Vec::new(),
            plan: None,
            account_id: None,
            account_email: None,
        }
    }
}

/// 算出采样口径的窗口标识：无账号时就是窗口 `id`，有账号时为 `<id>@<account_key>`。
///
/// [`QuotaSample::window_id`] 与额度告警的已宣布键都用它，所以换账号后燃速与告警
/// 从零起算，不与前一个账号的读数混算。归一化和告警共用这一个实现，免得两处
/// 写法走样；它放在这里而不是归一化文件里，是因为它定义的是采样点的键。
pub fn sample_window_id(id: &str, account_key: Option<&str>) -> String {
    match account_key {
        None => id.to_string(),
        Some(key) => format!("{id}@{key}"),
    }
}

/// 额度历史上的一个点：Store 存下来用于画燃速曲线的最小单位。
///
/// **这个类型的 `Serialize`/`Deserialize` 键名是旧 `store.json` 存档格式**：`windowId`、
/// `vendor`、`remainingPct`、`observedAt`、`resetAt`。今天只有导入路径
/// （`server/store/json_archive.rs` 只读解析旧存档）还在用它反序列化；`SqliteStore`
/// 直接走 SQL 列，不经过这份 serde 映射，但改名仍会让旧存档导入失败，不要改。
/// 时间是 ISO 8601 的 UTC 字符串，末尾 `Z`，小数位由
/// [`quotanest_protocol::datetime::format`] 决定——**不是固定三位**，
/// 亚毫秒三位为 0 才写三位，否则写六位。
///
/// `resetAt` 为空时**显式写 `null`，键不省**——与同在存档里的
/// [`crate::ports::ReadOffset`]（为空就不写键）正好相反，两者别照抄对方。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaSample {
    /// 采样口径的窗口标识：无账号时就是窗口 id，有账号时为
    /// `<窗口 id>@<accountKey>`，换账号后燃速从零起算，不与旧账号混算。
    pub window_id: String,

    /// 该采样所属的 Agent 厂商。
    pub vendor: String,

    /// 剩余百分比，已夹在 0 到 100 之间。
    pub remaining_pct: f64,

    /// 观测时间，永远是 UTC——由类型保证，所以 `from_json(to_json())`
    /// 能回到一个相等的值。
    #[serde(with = "quotanest_protocol::datetime::required")]
    pub observed_at: DateTime<Utc>,

    /// 该窗口的重置时间（UTC）；未知时为 `None`。
    #[serde(default, with = "quotanest_protocol::datetime::optional")]
    pub reset_at: Option<DateTime<Utc>>,
}

impl QuotaSample {
    /// 传进来是什么时区都行（调用方 `with_timezone(&Utc)` 即可），字段一律以 UTC 保存。
    pub fn new(
        window_id: impl Into<String>,
        vendor: impl Into<String>,
        remaining_pct: f64,
        observed_at: DateTime<Utc>,
        reset_at: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            window_id: window_id.into(),
            vendor: vendor.into(),
            remaining_pct,
            observed_at,
            reset_at,
        }
    }
}
