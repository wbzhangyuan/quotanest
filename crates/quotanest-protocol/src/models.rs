//! 报告模型：线协议里 `UsageReport` 及其组成部分的唯一定义。
//!
//! 三条序列化口径，改字段时一并守住：可选字段一律显式写 `null`，
//! **不要加 `skip_serializing_if`**（客户端按「键一定在」解析）；
//! 时间是 ISO 8601 UTC 字符串，形状见 [`crate::datetime`]；
//! token 计数是整数，从不四舍五入。
//!
//! **字段的声明顺序就是 JSON 的键序**，黄金夹具按字节比对，调整顺序会让它们变红。

use std::collections::BTreeMap;

use chrono::{DateTime, TimeDelta, Timelike, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::tags::VersionTag;

/// 回合状态。序列化成 camelCase 的变体名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub enum TurnState {
    /// 正在运行。
    Running,
    /// 已正常完成。
    Completed,
    /// 已结束但不算完成（例如被中断）。
    Ended,
}

/// 一个已登录的 vendor 账号。
///
/// 隐私边界：[`AccountInfo::key`] 是服务端用密钥做 HMAC 后的十六进制字符串，
/// 不包含账号原始 id；[`AccountInfo::email`] 是隐私规则的有意例外。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    /// 账号所属的 Agent 厂商，例如 "claude"、"codex"。
    pub vendor: String,
    /// HMAC 后的账号标识（十六进制），不是邮箱也不是账号原始 id。
    pub key: String,
    /// 套餐名，未知时为 `None`。
    #[serde(default)]
    pub plan: Option<String>,
    /// 登录邮箱：adapter 从本机账号档案读到什么就是什么，不做 HMAC、不改大小写；
    /// 读不到时为 `None`。
    ///
    /// 这是「隐私靠模型不靠过滤」的有意例外，与 `sessions[].title`、
    /// `turns[].message` 同列，上送到服务端之前要先裁定怎么处理。
    #[serde(default)]
    pub email: Option<String>,
    /// 观测到该账号时的 UTC 时间。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub observed_at: DateTime<Utc>,
    /// 是否为当前登录使用中的账号。
    pub is_current: bool,
}

/// 某个 vendor 账号的一个额度窗口，例如 Claude 的 5 小时会话窗口。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindow {
    /// 窗口标识，vendor 内唯一。
    pub id: String,
    /// 该窗口所属的 Agent 厂商。
    pub vendor: String,
    /// 窗口的展示名，例如 "5h"、"周窗口"。
    pub label: String,
    /// 剩余百分比，已夹在 0 到 100 之间。
    pub remaining_pct: f64,
    /// 观测到该窗口时的 UTC 时间。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub observed_at: DateTime<Utc>,
    /// 窗口的重置时间；过期不代表已重置，读数原样保留直到下次成功读取。
    #[serde(default, with = "crate::datetime::optional")]
    #[schemars(with = "Option<String>")]
    #[ts(type = "string | null")]
    pub reset_at: Option<DateTime<Utc>>,
    /// 窗口长度，未知时为 `None`；JSON 里是整数秒，键名 `windowDurationSeconds`。
    #[serde(
        rename = "windowDurationSeconds",
        default,
        with = "crate::duration::optional_seconds"
    )]
    #[schemars(with = "Option<i64>")]
    #[ts(type = "number | null")]
    pub window_duration: Option<TimeDelta>,
    /// 对应 [`AccountInfo::key`] 的账号标识；`None` 表示该窗口未归属到具体账号。
    #[serde(default)]
    pub account_key: Option<String>,
    /// 窗口作用域的模型家族；`None` 表示覆盖全部模型。
    #[serde(default)]
    pub model_family: Option<String>,
}

/// Agent 本地记录里的一次对话。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// 会话标识，vendor 内唯一。
    pub id: String,
    /// 该会话所属的 Agent 厂商。
    pub vendor: String,
    /// 会话标题，最多 256 字符（UTF-8）。
    pub title: String,
    /// 工作区目录名，不含完整路径。
    #[serde(default)]
    pub workspace: Option<String>,
    /// 会话使用的模型，未知时为 `None`。
    #[serde(default)]
    pub model: Option<String>,
    /// 会话开始时间，未知时为 `None`。
    #[serde(default, with = "crate::datetime::optional")]
    #[schemars(with = "Option<String>")]
    #[ts(type = "string | null")]
    pub started_at: Option<DateTime<Utc>>,
    /// 最近一次活动的 UTC 时间。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub last_activity_at: DateTime<Utc>,
    /// 会话是否仍然存活；缺键时当 `false`。
    #[serde(default)]
    pub is_live: bool,
}

/// 一个会话最新的回合：按 Agent 自身的生命周期记录判断它现在在做什么。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    /// 所属会话的标识。
    pub session_id: String,
    /// 回合标识，会话内唯一。
    pub turn_id: String,
    /// 该回合所属的 Agent 厂商。
    pub vendor: String,
    /// 回合当前状态。
    pub state: TurnState,
    /// 回合开始时间，未知时为 `None`。
    #[serde(default, with = "crate::datetime::optional")]
    #[schemars(with = "Option<String>")]
    #[ts(type = "string | null")]
    pub started_at: Option<DateTime<Utc>>,
    /// 最近一次观测到该回合时的 UTC 时间。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub observed_at: DateTime<Utc>,
    /// Agent 最后一条可见回复，最多 2 KB。从不包含推理过程、工具参数或工具结果。
    #[serde(default)]
    pub message: Option<String>,
}

impl Turn {
    /// 回合是否仍处于开放状态（运行中）。
    pub fn is_running(&self) -> bool {
        matches!(self.state, TurnState::Running)
    }
}

/// 一次 token 增量，供 [`TokenBucket::add`] 使用。四个计数各自默认 0，
/// 只给出关心的那几项即可。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenDelta {
    /// 输入 token 增量。
    pub input: u64,
    /// 输出 token 增量。
    pub output: u64,
    /// 缓存读取 token 增量。
    pub cache_read: u64,
    /// 缓存写入 token 增量。
    pub cache_write: u64,
}

/// 一个模型在一个 15 分钟周期内的 token 总量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct TokenBucket {
    /// 周期起始时间（UTC，已对齐到 15 分钟边界）。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub start: DateTime<Utc>,
    /// 该 token 用量所属的 Agent 厂商。
    pub vendor: String,
    /// 该 token 用量所属的模型。
    pub model: String,
    /// 输入 token 数；缺键时当 0。
    #[serde(default)]
    pub input: u64,
    /// 输出 token 数；缺键时当 0。
    #[serde(default)]
    pub output: u64,
    /// 缓存读取消耗的 token 数；缺键时当 0。
    #[serde(default)]
    pub cache_read: u64,
    /// 缓存写入消耗的 token 数；缺键时当 0。
    #[serde(default)]
    pub cache_write: u64,
}

impl TokenBucket {
    /// 周期长度：15 分钟。
    pub const PERIOD: TimeDelta = match TimeDelta::try_minutes(15) {
        Some(period) => period,
        None => unreachable!(),
    };

    /// 造一个空桶。
    pub fn empty(
        start: DateTime<Utc>,
        vendor: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            start,
            vendor: vendor.into(),
            model: model.into(),
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        }
    }

    /// 四类 token 之和。
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// 返回一个把给定增量累加进当前桶后的新实例（不可变，原实例不变）。
    pub fn add(&self, delta: TokenDelta) -> Self {
        Self {
            start: self.start,
            vendor: self.vendor.clone(),
            model: self.model.clone(),
            input: self.input + delta.input,
            output: self.output + delta.output,
            cache_read: self.cache_read + delta.cache_read,
            cache_write: self.cache_write + delta.cache_write,
        }
    }

    /// 把任意时间点向下取整到所在的 15 分钟周期起点（UTC）。
    pub fn period_start(time: DateTime<Utc>) -> DateTime<Utc> {
        // 减去分钟数对 15 取余的部分，即可落到 15 分钟边界（:00/:15/:30/:45）。
        let minute = time.minute() - time.minute() % 15;
        time.with_minute(minute)
            .and_then(|t| t.with_second(0))
            .and_then(|t| t.with_nanosecond(0))
            .expect("15 分钟边界一定是合法时间")
    }
}

/// 服务端一次采集得到的全部内容，是出口拿到的最终报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    /// 协议版本号：序列化恒为 [`UsageReport::SCHEMA_VERSION`]，
    /// 反序列化时读到什么都不影响解析——这个键从不参与判断，旧报文因此仍然解析得动。
    #[serde(default)]
    pub schema_version: VersionTag,
    /// 本次采集的 UTC 时间；客户端要原样展示它——电脑休眠时数据会停在这个时间。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub generated_at: DateTime<Utc>,
    /// 观测到的账号列表，去重后的登录账号集合；缺键时当空列表。
    #[serde(default)]
    pub accounts: Vec<AccountInfo>,
    /// 额度窗口；缺键时当空列表。
    #[serde(default)]
    pub quotas: Vec<QuotaWindow>,
    /// 会话；缺键时当空列表。
    #[serde(default)]
    pub sessions: Vec<Session>,
    /// 回合；缺键时当空列表。
    #[serde(default)]
    pub turns: Vec<Turn>,
    /// token 用量；缺键时当空列表。
    #[serde(default)]
    pub usage: Vec<TokenBucket>,
    /// 某个来源缺失或降级时给 UI 的说明，按 vendor 建索引；缺键时当空表。
    #[serde(default)]
    pub notices: BTreeMap<String, String>,
}

impl UsageReport {
    /// 协议版本号，当前固定为 1。
    pub const SCHEMA_VERSION: u32 = VersionTag::VALUE;

    /// 造一份只有采集时间、其余全空的报告；配 `..UsageReport::empty(t)` 用。
    pub fn empty(generated_at: DateTime<Utc>) -> Self {
        Self {
            schema_version: VersionTag,
            generated_at,
            accounts: Vec::new(),
            quotas: Vec::new(),
            sessions: Vec::new(),
            turns: Vec::new(),
            usage: Vec::new(),
            notices: BTreeMap::new(),
        }
    }

    /// 仍处于开放状态（运行中）的回合。
    pub fn running_turns(&self) -> impl Iterator<Item = &Turn> {
        self.turns.iter().filter(|turn| turn.is_running())
    }
}
