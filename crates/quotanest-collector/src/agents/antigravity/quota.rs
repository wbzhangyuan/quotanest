//! Antigravity (`agy`) 的额度读取能力：调用官方无头命令
//! `agy -p /usage --output-format json --print-timeout 15s`，
//! 解析主力 Gemini Models 的 5 小时与整周额度窗口。
//!
//! 只做翻译不做判断：百分比归一化、告警与读取节奏统一交给 core。
//! 规则见 `docs/27-antigravity-activity.md`。

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::{Map, Value};

use crate::agents::json::{text_of, time_of};

/// 传给 `agy` 的命令行参数：单次无头执行 `/usage` 斜杠命令并输出 JSON，
/// `num_turns == 0` 不触发模型推理、不消耗 Token。
pub const AGY_USAGE_ARGUMENTS: [&str; 6] = [
    "-p",
    "/usage",
    "--output-format",
    "json",
    "--print-timeout",
    "15s",
];

/// Antigravity 声明的默认通用窗口 id，交给 core 的摘要计算作优先级。
pub const DEFAULT_WINDOW_IDS: &[&str] = &["antigravity:gemini-5h", "antigravity:gemini-weekly"];

/// 单次额度查询的宿主兜底超时（略大于 CLI 自己的 `--print-timeout 15s`）。
const DEFAULT_QUOTA_TIMEOUT: Duration = Duration::from_secs(25);

/// stdout / stderr 最大读取字节预算，防止异常输出占满内存。
const MAX_OUTPUT_BYTES: u64 = 4 * 1024 * 1024;

/// 桌面端应用存储中记录最近登录邮箱的键名。
const APP_STORAGE_EMAIL_KEY: &str = "agy.onboarding.lastLoginUsername";

/// [`AGY_USAGE_ARGUMENTS`] 的拥有版。
pub fn agy_usage_arguments() -> Vec<String> {
    AGY_USAGE_ARGUMENTS
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// 把 `agy -p /usage --output-format json` 的 stdout 翻成 [`QuotaReading`]。
///
/// 全部有效模型分组均纳入窗口列表：
/// - 主力 `Gemini Models`（`gemini-5h` / `gemini-weekly`）映射为通用窗口（`QuotaScope::all()`）；
/// - 其余分组（如 `Claude and GPT models`、`Gemini 4 Argon` 等）映射为对应模型作用域
///   （`QuotaScope::model(...)`），供弹窗与主界面展示，同时不干扰通用摘要窗口选择。
pub fn parse_antigravity_usage(
    output: &str,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let decoded = decode_usage_object(output)
        .ok_or_else(|| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid json"))?;

    let status = decoded.get("status").and_then(Value::as_str);
    if status != Some("SUCCESS") {
        return Err(classify_error_object(&decoded));
    }

    let groups = decoded
        .get("command")
        .and_then(Value::as_object)
        .and_then(|command| command.get("data"))
        .and_then(Value::as_object)
        .and_then(|data| data.get("groups"))
        .and_then(Value::as_array)
        .ok_or_else(|| QuotaError::new(QuotaErrorKind::NoPlanQuota))?;

    let mut windows: Vec<RawWindow> = Vec::new();
    for group in groups {
        let Some(group_obj) = group.as_object() else {
            continue;
        };
        let group_name = text_of(group_obj.get("name"));
        let is_gemini_group = group_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case("Gemini Models"));
        let Some(buckets) = group_obj.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let Some(bucket_obj) = bucket.as_object() else {
                continue;
            };
            let id = text_of(bucket_obj.get("id"));
            let is_primary_bucket = id
                .as_deref()
                .is_some_and(|id| id == "gemini-5h" || id == "gemini-weekly");
            let scope = if is_gemini_group || is_primary_bucket {
                QuotaScope::all()
            } else {
                model_scope_for_group(group_name.as_deref(), id.as_deref())
            };
            if let Some(window) = parse_bucket(bucket_obj, id, scope)
                && !windows.iter().any(|existing| existing.id == window.id)
            {
                windows.push(window);
            }
        }
    }

    if windows.is_empty() {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    // 通用主力窗口在前，按模型分组的窗口在后；同组内短周期在前、id 字典序兜底。
    windows.sort_by(|a, b| {
        let rank_a = u8::from(a.scope.model_family.is_some());
        let rank_b = u8::from(b.scope.model_family.is_some());
        let duration_a = a.window_duration.map_or(i64::MAX, |d| d.num_seconds());
        let duration_b = b.window_duration.map_or(i64::MAX, |d| d.num_seconds());
        rank_a
            .cmp(&rank_b)
            .then_with(|| duration_a.cmp(&duration_b))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(QuotaReading {
        observed_at: now,
        windows,
        plan: None,
        account_id: None,
        account_email: None,
    })
}

fn model_scope_for_group(group_name: Option<&str>, bucket_id: Option<&str>) -> QuotaScope {
    if let Some(raw_name) = group_name.map(str::trim).filter(|name| !name.is_empty()) {
        if raw_name.eq_ignore_ascii_case("Claude and GPT models")
            || raw_name.eq_ignore_ascii_case("Claude / GPT")
        {
            return QuotaScope::model("claude-gpt", Some("Claude / GPT".to_string()));
        }
        let family = slugify_group(raw_name);
        return QuotaScope::model(family, Some(raw_name.to_string()));
    }
    if let Some(id) = bucket_id.map(str::trim).filter(|id| !id.is_empty()) {
        return QuotaScope::model(id.to_ascii_lowercase(), None);
    }
    QuotaScope::model("other", None)
}

fn slugify_group(name: &str) -> String {
    let mut slug = String::with_capacity(name.len());
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        "other".to_string()
    } else {
        slug
    }
}

/// 从 `app_storage.json` 读取最近登录邮箱（仅用于展示与多账号区分，读不到返回 `None`）。
pub fn parse_app_storage_email(text: &str) -> Option<String> {
    let map = serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })?;
    text_of(map.get(APP_STORAGE_EMAIL_KEY))
        .map(|email| email.trim().to_string())
        .filter(|email| !email.is_empty())
}

fn parse_bucket(
    bucket: &Map<String, Value>,
    id: Option<String>,
    scope: QuotaScope,
) -> Option<RawWindow> {
    let fraction = bucket.get("remaining_fraction")?.as_f64()?;
    if !fraction.is_finite() {
        return None;
    }
    let window_kind = bucket.get("window").and_then(Value::as_str);
    let duration = match window_kind {
        Some("5h") => Some(TimeDelta::hours(5)),
        Some("weekly") => Some(TimeDelta::days(7)),
        Some("daily") => Some(TimeDelta::days(1)),
        Some("monthly") => Some(TimeDelta::days(30)),
        _ => match id.as_deref() {
            Some(s) if s.ends_with("-5h") => Some(TimeDelta::hours(5)),
            Some(s) if s.ends_with("-weekly") => Some(TimeDelta::days(7)),
            _ => None,
        },
    };
    let window_id = id.unwrap_or_else(|| match (scope.model_family.as_deref(), window_kind) {
        (None, Some("5h")) => "gemini-5h".to_string(),
        (None, _) => "gemini-weekly".to_string(),
        (Some(family), Some(kind)) => format!("{family}-{kind}"),
        (Some(family), None) => family.to_string(),
    });
    let remaining = fraction.clamp(0.0, 1.0);
    let used_percent = (1.0 - remaining) * 100.0;
    Some(RawWindow {
        id: window_id,
        used_percent,
        resets_at: time_of(bucket.get("reset_time")),
        window_duration: duration,
        scope,
    })
}

/// 解析输出中的 JSON 对象：先尝试整段解码，失败则从后往前找最后一个 JSON 对象行，
/// 容忍 CLI 在前置日志中打印的非 JSON 诊断行。
fn decode_usage_object(output: &str) -> Option<Map<String, Value>> {
    let trimmed = output.trim();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(trimmed) {
        return Some(map);
    }
    for line in trimmed.lines().rev() {
        let candidate = line.trim();
        if candidate.starts_with('{')
            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(candidate)
        {
            return Some(map);
        }
    }
    None
}

fn classify_error_object(decoded: &Map<String, Value>) -> QuotaError {
    let message = text_of(decoded.get("error"))
        .or_else(|| text_of(decoded.get("message")))
        .or_else(|| text_of(decoded.get("response")));
    if let Some(text) = message.as_deref() {
        if looks_like_not_logged_in(text) {
            return QuotaError::new(QuotaErrorKind::NotLoggedIn);
        }
        if looks_like_no_plan_quota(text) {
            return QuotaError::new(QuotaErrorKind::NoPlanQuota);
        }
    }
    QuotaError::new(QuotaErrorKind::EngineFailed)
}

fn looks_like_not_logged_in(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("not logged in")
        || lower.contains("not authenticated")
        || lower.contains("unauthenticated")
        || lower.contains("sign in")
        || lower.contains("log in")
        || lower.contains("login required")
}

fn looks_like_no_plan_quota(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("api key")
        || lower.contains("gemini_api_key")
        || lower.contains("no quota")
        || lower.contains("quota unavailable")
}

/// Antigravity 的 [`QuotaCapability`]：拉起本机 `agy` 读取一次主力 Gemini 额度。
pub struct AntigravityQuota {
    platform: Arc<dyn Platform>,
    executable: String,
    clock: Arc<dyn Clock>,
    timeout: Duration,
    app_storage_candidates: Vec<String>,
}

impl AntigravityQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        executable: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            executable: executable.into(),
            clock,
            timeout: DEFAULT_QUOTA_TIMEOUT,
            app_storage_candidates: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_app_storage_candidates(mut self, paths: Vec<String>) -> Self {
        self.app_storage_candidates = paths;
        self
    }

    async fn read_account_email(&self) -> Option<String> {
        for path in &self.app_storage_candidates {
            if let Ok(text) = self.platform.fs().read_as_string(path).await
                && let Some(email) = parse_app_storage_email(&text)
            {
                return Some(email);
            }
        }
        None
    }
}

#[async_trait]
impl QuotaCapability for AntigravityQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let process = self
            .platform
            .processes()
            .start(&self.executable, &agy_usage_arguments(), None, None)
            .await
            .map_err(|error| {
                QuotaError::with_detail(QuotaErrorKind::EngineFailed, error.summary)
            })?;

        let _ = process.close_stdin().await;

        let read_future = async {
            let stdout_handle = process.take_stdout_lines();
            let stderr_handle = process.take_stderr_lines();
            let stdout_task = async {
                let mut lines = Vec::new();
                let mut used = 0_u64;
                if let Some(mut rx) = stdout_handle {
                    while let Some(line) = rx.recv().await {
                        used = used.saturating_add(line.len() as u64 + 1);
                        if used > MAX_OUTPUT_BYTES {
                            break;
                        }
                        lines.push(line);
                    }
                }
                lines.join("\n")
            };
            let stderr_task = async {
                let mut lines = Vec::new();
                let mut used = 0_u64;
                if let Some(mut rx) = stderr_handle {
                    while let Some(line) = rx.recv().await {
                        used = used.saturating_add(line.len() as u64 + 1);
                        if used > MAX_OUTPUT_BYTES {
                            break;
                        }
                        lines.push(line);
                    }
                }
                lines.join("\n")
            };
            let (stdout, stderr, exit_code) =
                tokio::join!(stdout_task, stderr_task, process.exit_code());
            (stdout, stderr, exit_code)
        };

        let result = tokio::time::timeout(self.timeout, read_future).await;
        let _ = process.kill().await;

        let (stdout, stderr, exit_code) = match result {
            Ok(parts) => parts,
            Err(_) => return Err(QuotaError::new(QuotaErrorKind::Timeout)),
        };

        let now = self.clock.now();
        match parse_antigravity_usage(&stdout, now) {
            Ok(mut reading) => {
                if let Some(email) = self.read_account_email().await {
                    reading.account_id = Some(email.clone());
                    reading.account_email = Some(email);
                }
                Ok(reading)
            }
            Err(error) => {
                let combined = format!("{stdout}\n{stderr}");
                if looks_like_not_logged_in(&combined) {
                    return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
                }
                if exit_code == 2 || looks_like_no_plan_quota(&combined) {
                    return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
                }
                if exit_code != 0 {
                    return Err(QuotaError::with_detail(
                        QuotaErrorKind::EngineFailed,
                        format!("exit {exit_code}"),
                    ));
                }
                Err(error)
            }
        }
    }
}
