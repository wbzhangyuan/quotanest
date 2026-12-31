//! Claude Code 的额度能力：拉起 `claude` 引擎问一次 `get_usage`，把那一行
//! `control_response` 翻成 [`QuotaReading`]，再用本机账号档案补上套餐与账号标识。
//!
//! 协议里的常量（命令行参数、请求行、环境变量、响应里的键名）全在这个文件里，
//! [`EngineQuota`] 配方不认识它们；配方只负责进程生命周期与超时。
//!
//! 两点形状：[`ParseLine`] 返回 `Result<Option<_>, QuotaError>`——
//! 「读不懂这一行」是 `Ok(None)`，「这次取数失败」是 `Err`，两者不能混；
//! 能力对象持整个 `Arc<dyn Platform>`（`fs()` / `processes()` 返回借用，持不住）。
//!
//! **隐私**：`auth status --json` 的输出只读 `loggedIn` 一个键，里面的 email 与
//! orgId 不进任何模型；账号档案取套餐档次、账号 uuid（只做 HMAC）与登录邮箱
//! （`oauthAccount.emailAddress`，原样进 `AccountInfo.email`，是隐私规则的有意例外）。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::{Map, Value};

use crate::agents::json::{text_of, time_of};
use crate::recipes::{ENGINE_EXIT_DRAIN, EngineQuota, ParseLine};

/// 探针请求的 id：[`parse_claude_usage_line`] 只认响应里带这个 id 的行。
pub const CLAUDE_USAGE_REQUEST_ID: &str = "quotanest-usage";

/// 起引擎的命令行参数：单次（`-p`）、双向 stream-json、关掉全部 hook
/// （别让探针触发用户自己的 hook）。
pub const CLAUDE_USAGE_ARGUMENTS: [&str; 8] = [
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--settings",
    r#"{"disableAllHooks":true}"#,
];

/// 进程起来之后写进 stdin 的那一行请求。
///
/// 里面的 `request_id` 就是 [`CLAUDE_USAGE_REQUEST_ID`]；Rust 的 `concat!` 只吃字面量，
/// 拼不进常量，所以这里整条写死，由测试守住两者一致。
pub const CLAUDE_USAGE_REQUEST_LINE: &str = r#"{"type":"control_request","request_id":"quotanest-usage","request":{"subtype":"get_usage"}}"#;

/// 引擎环境里额外加的那一项的键：告诉 Claude Code 是谁在调它。
pub const CLAUDE_ENTRYPOINT_ENV: &str = "CLAUDE_CODE_ENTRYPOINT";

/// 引擎环境里额外加的那一项的值。
pub const CLAUDE_ENTRYPOINT: &str = "quotanest";

/// 查登录状态的子命令，`noPlanQuota` 时才跑一次。
pub const CLAUDE_AUTH_STATUS_ARGUMENTS: [&str; 3] = ["auth", "status", "--json"];

/// `auth status --json` 的 stdout 累计字节预算，与 `EngineQuota::new` 给引擎配方的
/// 默认上限相同。超出就当读不出登录状态，防止跑飞的子进程把内存吃光。
const AUTH_STATUS_MAX_STDOUT_BYTES: u64 = 8 * 1024 * 1024;

/// 老键 → 模型家族。只在 `limits[]` 没给出同 family 的窗口时兜底。
const LEGACY_MODEL_WINDOWS: [(&str, &str); 2] =
    [("seven_day_opus", "opus"), ("seven_day_sonnet", "sonnet")];

/// [`CLAUDE_USAGE_ARGUMENTS`] 的拥有版，端口要的是 `Vec<String>`。
pub fn claude_usage_arguments() -> Vec<String> {
    CLAUDE_USAGE_ARGUMENTS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// [`CLAUDE_AUTH_STATUS_ARGUMENTS`] 的拥有版。
pub fn claude_auth_status_arguments() -> Vec<String> {
    CLAUDE_AUTH_STATUS_ARGUMENTS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// 引擎环境里额外加的一项（与父进程环境合并由平台层负责）。
pub fn claude_engine_environment() -> BTreeMap<String, String> {
    BTreeMap::from([(
        CLAUDE_ENTRYPOINT_ENV.to_string(),
        CLAUDE_ENTRYPOINT.to_string(),
    )])
}

/// 会话窗口的长度。
fn session_window() -> TimeDelta {
    TimeDelta::hours(5)
}

/// 周窗口的长度（全部模型与按模型的窗口都是它）。
fn weekly_window() -> TimeDelta {
    TimeDelta::days(7)
}

/// 把引擎的一行 stdout 翻成读数；读不懂返回 `Ok(None)`，判定出失败返回 `Err`。
///
/// 纯函数、不做 IO（它跑在配方的行回调里）。规则：
/// - 只认 `type == "control_response"` 且 `response.request_id` 是
///   [`CLAUDE_USAGE_REQUEST_ID`] 的行，其余一律 `Ok(None)`（噪音行、别人的响应）。
/// - `response.subtype == "error"` → [`QuotaErrorKind::EngineFailed`]，detail 取
///   `response.error`。
/// - `rate_limits_available != true` → [`QuotaErrorKind::NoPlanQuota`]。这里只能
///   判到「没有套餐额度」，究竟是没登录还是按量计费要另外拉一次登录状态，那是
///   [`ClaudeQuota::read`] 的事。
/// - 返回的 [`QuotaReading::plan`] 只是响应里的 `subscription_type`，档案带来的
///   细分档位（如 `max_5x`）由 [`ClaudeQuota::read`] 用 [`claude_plan`] 补。
pub fn parse_claude_usage_line(
    line: &str,
    now: DateTime<Utc>,
) -> Result<Option<QuotaReading>, QuotaError> {
    let Some(decoded) = try_decode_object(line) else {
        return Ok(None);
    };
    if decoded.get("type").and_then(Value::as_str) != Some("control_response") {
        return Ok(None);
    }

    let Some(Value::Object(response)) = decoded.get("response") else {
        return Ok(None);
    };
    if response.get("request_id").and_then(Value::as_str) != Some(CLAUDE_USAGE_REQUEST_ID) {
        return Ok(None);
    }

    if response.get("subtype").and_then(Value::as_str) == Some("error") {
        return Err(match response.get("error") {
            None | Some(Value::Null) => QuotaError::new(QuotaErrorKind::EngineFailed),
            Some(Value::String(text)) => {
                QuotaError::with_detail(QuotaErrorKind::EngineFailed, text.clone())
            }
            Some(other) => QuotaError::with_detail(QuotaErrorKind::EngineFailed, other.to_string()),
        });
    }

    let Some(Value::Object(payload)) = response.get("response") else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "control_response 没有 response 负载",
        ));
    };
    if payload.get("rate_limits_available") != Some(&Value::Bool(true)) {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    let empty = Map::new();
    let rate_limits = match payload.get("rate_limits") {
        Some(Value::Object(map)) => map,
        _ => &empty,
    };
    Ok(Some(QuotaReading {
        observed_at: now,
        windows: windows_of(rate_limits),
        plan: text_of(payload.get("subscription_type")),
        account_id: None,
        account_email: None,
    }))
}

/// 按裁定的顺序产出窗口：five_hour、seven_day、按模型的周窗口（family 升序）。
fn windows_of(rate_limits: &Map<String, Value>) -> Vec<RawWindow> {
    let mut windows = Vec::new();

    if let Some(session) = top_level_window(
        rate_limits.get("five_hour"),
        "five_hour",
        session_window(),
        QuotaScope::all(),
    ) {
        windows.push(session);
    }
    if let Some(weekly) = top_level_window(
        rate_limits.get("seven_day"),
        "seven_day",
        weekly_window(),
        QuotaScope::all(),
    ) {
        windows.push(weekly);
    }

    // family → 窗口。`limits[]` 是权威来源，同一 family 只留第一条。
    // 用 `BTreeMap`：迭代序本来就是 family 升序，不必末尾再排一次。
    let mut by_family: BTreeMap<String, RawWindow> = BTreeMap::new();
    if let Some(Value::Array(limits)) = rate_limits.get("limits") {
        for entry in limits {
            if let Some(window) = scoped_window(entry) {
                let family = window
                    .scope
                    .model_family
                    .clone()
                    .expect("scoped_window 只产出带 family 的窗口");
                by_family.entry(family).or_insert(window);
            }
        }
    }
    // 老键只兜底：`limits[]` 已经给出同 family 的窗口时不重复出一条。
    for (key, family) in LEGACY_MODEL_WINDOWS {
        if by_family.contains_key(family) {
            continue;
        }
        if let Some(window) = top_level_window(
            rate_limits.get(key),
            &format!("seven_day_{family}"),
            weekly_window(),
            QuotaScope::model(family, None),
        ) {
            by_family.insert(family.to_string(), window);
        }
    }

    windows.extend(by_family.into_values());
    windows
}

/// `rate_limits` 下一个顶层窗口对象：缺席、为 null、没有 `utilization` 都跳过。
fn top_level_window(
    value: Option<&Value>,
    id: &str,
    duration: TimeDelta,
    scope: QuotaScope,
) -> Option<RawWindow> {
    let Some(Value::Object(value)) = value else {
        return None;
    };
    let utilization = value.get("utilization")?.as_f64()?;
    Some(RawWindow {
        id: id.to_string(),
        used_percent: utilization,
        resets_at: time_of(value.get("resets_at")),
        window_duration: Some(duration),
        scope,
    })
}

/// `rate_limits.limits[]` 里的一项：只取 `weekly_scoped` 且带 `scope.model` 的。
///
/// family 取 `display_name` 小写（本机实测 `id` 为 null、`display_name` 是家族名
/// "Fable"），没有 display_name 才退回 `id` 小写；两个都没有就没法命名，跳过。
/// `session` / `weekly_all` 与顶层键重复，在这里自然被 `kind` 判断挡掉。
fn scoped_window(entry: &Value) -> Option<RawWindow> {
    let Value::Object(entry) = entry else {
        return None;
    };
    if entry.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
        return None;
    }

    let Some(Value::Object(scope)) = entry.get("scope") else {
        return None;
    };
    let Some(Value::Object(model)) = scope.get("model") else {
        return None;
    };

    let display_name = text_of(model.get("display_name"));
    let family = display_name
        .clone()
        .or_else(|| text_of(model.get("id")))?
        .to_lowercase();

    let percent = entry.get("percent")?.as_f64()?;

    Some(RawWindow {
        id: format!("seven_day_{family}"),
        used_percent: percent,
        resets_at: time_of(entry.get("resets_at")),
        window_duration: Some(weekly_window()),
        scope: QuotaScope::model(family, display_name),
    })
}

/// 算套餐名：`subscription_type` 是基础值，只有 `max` 才去档案里细分档位。
///
/// `oauthAccount.organizationType == "claude_max"` 时看
/// `userRateLimitTier ?? organizationRateLimitTier`：`default_claude_max_5x` →
/// `max_5x`、`default_claude_max_20x` → `max_20x`，其余保持 `subscription_type`。
/// 档案读不到（`profile` 为 `None`）也保持 `subscription_type`。
pub fn claude_plan(
    subscription_type: Option<&str>,
    profile: Option<&Map<String, Value>>,
) -> Option<String> {
    let keep = || subscription_type.map(str::to_string);
    if subscription_type != Some("max") {
        return keep();
    }

    let Some(Value::Object(account)) = profile.and_then(|profile| profile.get("oauthAccount"))
    else {
        return keep();
    };
    if account.get("organizationType").and_then(Value::as_str) != Some("claude_max") {
        return keep();
    }

    let tier = text_of(account.get("userRateLimitTier"))
        .or_else(|| text_of(account.get("organizationRateLimitTier")));
    match tier.as_deref() {
        Some("default_claude_max_5x") => Some("max_5x".to_string()),
        Some("default_claude_max_20x") => Some("max_20x".to_string()),
        _ => keep(),
    }
}

/// 档案里的账号原始标识：`oauthAccount.accountUuid`，缺失退 `organizationUuid`。
///
/// 这是 HMAC 之前的值，只在进程内用；出口里的 `accountKey` 由领域层算。
/// 空串按「没有账号」处理（[`json::text_of`](crate::agents::json::text_of)）：漏掉这一支的表现是采样 id
/// 多一个 `@`、告警键跟着变，迁移后认不出旧键、已发过的告警重发一遍。
pub fn claude_account_id(profile: Option<&Map<String, Value>>) -> Option<String> {
    let Some(Value::Object(account)) = profile.and_then(|profile| profile.get("oauthAccount"))
    else {
        return None;
    };
    text_of(account.get("accountUuid")).or_else(|| text_of(account.get("organizationUuid")))
}

/// 档案里的登录邮箱：`oauthAccount.emailAddress`，空串按「读不到」处理。
///
/// 原样出口到 `AccountInfo::email`，不做 HMAC、不改大小写；它是隐私规则的
/// 有意例外，上送前要裁定。账号标识另走 [`claude_account_id`]，两者互不影响。
pub fn claude_account_email(profile: Option<&Map<String, Value>>) -> Option<String> {
    let Some(Value::Object(account)) = profile.and_then(|profile| profile.get("oauthAccount"))
    else {
        return None;
    };
    text_of(account.get("emailAddress"))
}

/// `claude auth status --json` 的输出里读登录状态；读不出来返回 `None`。
///
/// `None` 与 `Some(true)` 对调用方是一回事（维持 `noPlanQuota`），只有明确的
/// `Some(false)` 才说明是没登录。
pub fn parse_claude_auth_status(output: &str) -> Option<bool> {
    let decoded = try_decode_object(output.trim())?;
    decoded.get("loggedIn").and_then(Value::as_bool)
}

/// Claude Code 的 [`QuotaCapability`]：包着 [`EngineQuota`] 的一层薄壳。
///
/// 薄壳做两件配方不该知道的事：
/// - 引擎报 `noPlanQuota` 时再拉一次 `auth status --json`，把「其实是没登录」
///   分出来（[`QuotaErrorKind::NotLoggedIn`]）。
/// - 成功之后读一次账号档案，把套餐细分档位、账号标识与登录邮箱补进读数。档案每次
///   [`ClaudeQuota::read`] 都重读，因为用户随时可能换号。
pub struct ClaudeQuota {
    /// 平台句柄，壳只用它的 `fs()` 与 `processes()`。
    platform: Arc<dyn Platform>,
    /// `claude` 可执行文件的路径。
    executable: String,
    /// 子进程的工作目录，即 Claude Code 的配置目录。
    working_directory: Option<String>,
    /// 账号档案（`.claude.json`）的路径；没有时为 `None`。
    profile_path: Option<String>,
    /// 观测时间的来源。
    clock: Arc<dyn Clock>,
    /// 引擎那一问的总时限。
    timeout: Duration,
    /// `auth status --json` 的时限，到期就当作读不出登录状态。
    auth_timeout: Duration,
    /// 退出码先于答案落定时，再给 stdout 多少时间读到末尾。
    exit_drain: Duration,
}

impl ClaudeQuota {
    /// 必填项在参数表上，带默认值的那几个用下面的 `with_*` 追加。
    ///
    /// `working_directory` 应当传配置目录：别让探针变成某个项目的会话。
    /// `profile_path` 缺省表示没有档案可读，套餐就保持响应里的原值。
    pub fn new(
        platform: Arc<dyn Platform>,
        executable: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            executable: executable.into(),
            working_directory: None,
            profile_path: None,
            clock,
            timeout: Duration::from_secs(30),
            auth_timeout: Duration::from_secs(5),
            exit_drain: ENGINE_EXIT_DRAIN,
        }
    }

    /// 子进程的工作目录，即 Claude Code 的配置目录。
    #[must_use]
    pub fn with_working_directory(mut self, directory: impl Into<String>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    /// 账号档案（`.claude.json`）的路径。
    #[must_use]
    pub fn with_profile_path(mut self, path: impl Into<String>) -> Self {
        self.profile_path = Some(path.into());
        self
    }

    /// 引擎那一问的总时限。
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// `auth status --json` 的时限。
    #[must_use]
    pub fn with_auth_timeout(mut self, timeout: Duration) -> Self {
        self.auth_timeout = timeout;
        self
    }

    /// 退出码先于答案落定时，再给 stdout 多少时间读到末尾。
    #[must_use]
    pub fn with_exit_drain(mut self, exit_drain: Duration) -> Self {
        self.exit_drain = exit_drain;
        self
    }

    /// 现搭一个引擎配方。
    ///
    /// 每次 `read` 现搭一个：配方本身没有状态，建它只是复制几个参数，
    /// 于是 `with_*` 追加参数时不必反过来重建一个已经建好的配方。
    fn engine(&self) -> EngineQuota {
        let mut engine = EngineQuota::new(
            self.platform.clone(),
            self.executable.clone(),
            claude_usage_arguments(),
            CLAUDE_USAGE_REQUEST_LINE,
            usage_parse_line(),
            self.clock.clone(),
        )
        .with_environment(claude_engine_environment())
        .with_timeout(self.timeout)
        .with_exit_drain(self.exit_drain);
        if let Some(directory) = &self.working_directory {
            engine = engine.with_working_directory(directory.clone());
        }
        engine
    }

    /// 读账号档案；读不到、不是 JSON、不是对象都返回 `None`，不算错。
    async fn read_profile(&self) -> Option<Map<String, Value>> {
        let path = self.profile_path.as_deref()?;
        let text = self.platform.fs().read_as_string(path).await.ok()?;
        try_decode_object(&text)
    }

    /// 拉一次 `auth status --json`：只收 stdout，[`ClaudeQuota::with_auth_timeout`]
    /// 到期就放弃，无论成败收完即杀进程。读不出登录状态返回 `None`。
    ///
    /// 隐私：整份输出只进 [`parse_claude_auth_status`]，它只取 `loggedIn` 一个键。
    async fn read_logged_in(&self) -> Option<bool> {
        // 拉不起来时没有进程要收拾，直接放弃。
        let process = self
            .platform
            .processes()
            .start(
                &self.executable,
                &claude_auth_status_arguments(),
                self.working_directory.as_deref(),
                Some(&claude_engine_environment()),
            )
            .await
            .ok()?;

        // 读到流结束为止，整份收下再解析；累计字节数超预算就当读不出登录状态。
        let joined = tokio::time::timeout(self.auth_timeout, async {
            let mut lines = Vec::new();
            let mut used: u64 = 0;
            if let Some(mut stdout) = process.take_stdout_lines() {
                while let Some(line) = stdout.recv().await {
                    used += line.len() as u64 + 1;
                    if used > AUTH_STATUS_MAX_STDOUT_BYTES {
                        return None;
                    }
                    lines.push(line);
                }
            }
            Some(lines.join("\n"))
        })
        .await;

        let logged_in = joined
            .ok()
            .flatten()
            .and_then(|output| parse_claude_auth_status(&output));
        // 无论成败收完即杀。
        let _ = process.kill().await;
        logged_in
    }
}

#[async_trait]
impl QuotaCapability for ClaudeQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let reading = match self.engine().read().await {
            Ok(reading) => reading,
            Err(error) => {
                if error.kind != QuotaErrorKind::NoPlanQuota {
                    return Err(error);
                }
                // 只有明确的 loggedIn == false 才改判；拉不起来、超时、不是 JSON 都维持原判。
                if self.read_logged_in().await == Some(false) {
                    return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
                }
                return Err(error);
            }
        };

        let profile = self.read_profile().await;
        Ok(QuotaReading {
            observed_at: reading.observed_at,
            windows: reading.windows,
            plan: claude_plan(reading.plan.as_deref(), profile.as_ref()),
            account_id: claude_account_id(profile.as_ref()),
            account_email: claude_account_email(profile.as_ref()),
        })
    }
}

/// 把 [`parse_claude_usage_line`] 包成配方要的回调。
fn usage_parse_line() -> ParseLine {
    Arc::new(parse_claude_usage_line)
}

/// 解析 JSON 对象，任何解析错误、或者根不是对象都当「读不懂」。
fn try_decode_object(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}
