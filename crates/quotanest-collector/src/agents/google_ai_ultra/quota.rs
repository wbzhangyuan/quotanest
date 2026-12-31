//! Google AI Ultra 第三方月度额度查询与解析。
//!
//! - Endpoint：`GET https://generativelanguage.googleapis.com/v1alpha:getUsagePerUserQuota`
//! - 认证：`Authorization: Bearer <access_token>`（普通 OAuth Bearer token，经 `curl --config -`
//!   标准输入传递，命令行与日志绝不出现明文 token）。
//! - 凭据来源：仅读取本机 Pi 的 `<PI_CODING_AGENT_DIR 或 ~/.pi/agent>/auth.json` 中的
//!   `google-ai-ultra` OAuth 条目；过期或遇 401/403 时调用
//!   `pi auth print-bearer-token --provider google-ai-ultra` 自动刷新，绝不读取
//!   `GEMINI_API_KEY`、Antigravity 或 Gemini App 凭据。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{
    QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow,
    USAGE_SHARE_MODEL_FAMILY_PREFIX,
};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::Value;

use crate::agents::json::time_of;
use crate::agents::pi::adapter::PI_AGENT_DIR_ENV;
use crate::recipes::{
    DEFAULT_HTTP_TIMEOUT, http_get_json, locate_executable, run_command_with_stdin,
};

/// 只读额度接口地址。
pub const GOOGLE_AI_ULTRA_QUOTA_URL: &str =
    "https://generativelanguage.googleapis.com/v1alpha:getUsagePerUserQuota";

/// `~/.pi/agent/auth.json` 中的 provider 键名。
pub const GOOGLE_AI_ULTRA_PROVIDER_KEY: &str = "google-ai-ultra";

/// 默认优先展示窗口 id。
pub const DEFAULT_WINDOW_IDS: &[&str] = &["google-ai-ultra:monthly"];

/// 未登录或 7 天 OAuth 授权过期时的中文引导。
pub const RELOGIN_HINT: &str = "未登录或授权已过期，请运行 pi auth login google-ai-ultra";

/// Token 过期前预留的提前刷新窗口（秒）。
const EXPIRY_SAFETY_MARGIN_SECONDS: i64 = 60;

/// 从 `~/.pi/agent/auth.json` 解析出的 `google-ai-ultra` OAuth 凭据摘要。
///
/// 不实现 `Debug` 里的明文输出：避免意外通过 `{:?}` 打印访问令牌。
#[derive(Clone, PartialEq, Eq)]
pub struct PiOAuthCredential {
    pub access: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl std::fmt::Debug for PiOAuthCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PiOAuthCredential")
            .field("has_access", &self.access.is_some())
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// 计算 Pi 的 `auth.json` 路径；遵循 `PI_CODING_AGENT_DIR` 覆盖约定。
pub fn pi_auth_path(platform: &Arc<dyn Platform>) -> String {
    let agent_dir = platform
        .environment()
        .get(PI_AGENT_DIR_ENV)
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| {
            platform
                .paths()
                .join(&[platform.paths().home(), ".pi", "agent"])
        });
    platform.paths().join(&[&agent_dir, "auth.json"])
}

/// 定位本机 `pi` 可执行文件。
pub(crate) async fn locate_pi_executable(platform: &Arc<dyn Platform>) -> Option<String> {
    let paths = platform.paths();
    let explicit = [
        paths.join(&[paths.home(), ".local", "bin", "pi"]),
        "/opt/homebrew/bin/pi".to_string(),
        "/usr/local/bin/pi".to_string(),
    ];
    let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
    locate_executable(platform.as_ref(), &["pi"], &refs).await
}

/// 快速判断 `auth.json` 文本中是否包含 `google-ai-ultra` OAuth 条目。
pub fn has_pi_google_ai_ultra_entry(text: &str) -> bool {
    parse_pi_google_ai_ultra_auth(text).is_ok()
}

/// 从 `auth.json` 文本解析 `google-ai-ultra` 的 OAuth 凭据。
///
/// 仅接受 OAuth 条目（`type` 缺省或为 `"oauth"`），拒绝 API Key 条目以保持渠道严格隔离。
pub fn parse_pi_google_ai_ultra_auth(text: &str) -> Result<PiOAuthCredential, QuotaError> {
    let root: Value = serde_json::from_str(text)
        .map_err(|_| QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT))?;
    let Some(entry) = root
        .as_object()
        .and_then(|obj| obj.get(GOOGLE_AI_ULTRA_PROVIDER_KEY))
        .and_then(Value::as_object)
    else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::NotLoggedIn,
            RELOGIN_HINT,
        ));
    };

    if let Some(auth_type) = entry.get("type").and_then(Value::as_str)
        && !auth_type.trim().eq_ignore_ascii_case("oauth")
    {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::NotLoggedIn,
            RELOGIN_HINT,
        ));
    }

    let access = entry
        .get("access")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string);
    let expires_at = entry.get("expires").and_then(parse_epoch_timestamp);

    Ok(PiOAuthCredential { access, expires_at })
}

/// 解析 `GET /v1alpha:getUsagePerUserQuota` 响应体。
///
/// - 缺少 `remainingPercentage`（如 HTTP 200 `{}`）时返回 `NoPlanQuota`，不伪造 `0%` 或 `100%`。
/// - 已用百分比 = `100 - remainingPercentage`，保留 1 位小数，范围夹紧 `[0, 100]`。
/// - `modelUsages` 按 `usedPercentage` 降序排列，并通过 `usage-share:<modelId>` 承载。
pub fn parse_google_ai_ultra_quota(
    value: &Value,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let Some(obj) = value.as_object() else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "invalid json",
        ));
    };

    let remaining_raw = match obj.get("remainingPercentage") {
        None | Some(Value::Null) => {
            return Err(QuotaError::with_detail(
                QuotaErrorKind::NoPlanQuota,
                "响应缺少 remainingPercentage",
            ));
        }
        Some(field) => match field.as_f64().filter(|v| v.is_finite()) {
            Some(v) => v,
            None => {
                return Err(QuotaError::with_detail(
                    QuotaErrorKind::EngineFailed,
                    "invalid remainingPercentage",
                ));
            }
        },
    };

    let clamped_remaining = remaining_raw.clamp(0.0, 100.0);
    let used_percent = round_one_decimal((100.0 - clamped_remaining).clamp(0.0, 100.0));
    let reset_at = time_of(obj.get("resetTime"));

    let mut windows = vec![RawWindow {
        id: "monthly".to_string(),
        used_percent,
        resets_at: reset_at,
        window_duration: Some(TimeDelta::days(30)),
        scope: QuotaScope::all(),
    }];

    if let Some(items) = obj.get("modelUsages").and_then(Value::as_array) {
        let mut by_model = BTreeMap::<String, f64>::new();
        for item in items {
            let Some(item_obj) = item.as_object() else {
                continue;
            };
            let Some(model_id) = item_obj
                .get("modelId")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let Some(raw_used) = item_obj
                .get("usedPercentage")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let clamped = raw_used.clamp(0.0, 100.0);
            by_model
                .entry(model_id.to_string())
                .and_modify(|sum| *sum = (*sum + clamped).clamp(0.0, 100.0))
                .or_insert(clamped);
        }

        let mut sorted: Vec<(String, f64)> = by_model
            .into_iter()
            .map(|(model_id, pct)| (model_id, round_one_decimal(pct)))
            .collect();
        sorted.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        for (model_id, share_pct) in sorted {
            let slug = slugify_model_id(&model_id);
            windows.push(RawWindow {
                id: format!("usage-share:{slug}"),
                used_percent: share_pct,
                resets_at: reset_at,
                window_duration: None,
                scope: QuotaScope::model(
                    format!("{USAGE_SHARE_MODEL_FAMILY_PREFIX}{model_id}"),
                    Some(model_id),
                ),
            });
        }
    }

    Ok(QuotaReading {
        observed_at: now,
        windows,
        plan: Some("Google AI Ultra (第三方)".to_string()),
        account_id: None,
        account_email: None,
    })
}

/// Google AI Ultra 第三方只读额度能力实现。
pub struct GoogleAiUltraQuota {
    platform: Arc<dyn Platform>,
    auth_path: String,
    pi_executable: Option<String>,
    clock: Arc<dyn Clock>,
}

impl GoogleAiUltraQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        auth_path: String,
        pi_executable: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            auth_path,
            pi_executable,
            clock,
        }
    }

    async fn refresh_bearer_token(&self) -> Result<String, QuotaError> {
        let executable = match self.pi_executable.clone() {
            Some(path) => path,
            None => locate_pi_executable(&self.platform).await.ok_or_else(|| {
                QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT)
            })?,
        };
        let args = vec![
            "auth".to_string(),
            "print-bearer-token".to_string(),
            "--provider".to_string(),
            GOOGLE_AI_ULTRA_PROVIDER_KEY.to_string(),
        ];
        let output = run_command_with_stdin(
            &self.platform,
            &executable,
            &args,
            &[],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await
        .map_err(|err| {
            if err.kind == QuotaErrorKind::Timeout {
                err
            } else {
                QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT)
            }
        })?;

        if output.exit_code != 0 {
            return Err(QuotaError::with_detail(
                QuotaErrorKind::NotLoggedIn,
                RELOGIN_HINT,
            ));
        }

        // 只取首个非空行且不将 stdout/stderr 原文放入任何错误消息，防止明文令牌泄露。
        let token = output
            .stdout
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .ok_or_else(|| QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT))?;
        Ok(token.to_string())
    }

    async fn fetch_quota(&self, bearer_token: &str) -> Result<Value, QuotaError> {
        let auth = format!("Bearer {bearer_token}");
        http_get_json(
            &self.platform,
            GOOGLE_AI_ULTRA_QUOTA_URL,
            &[("Authorization", &auth), ("Accept", "application/json")],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await
    }
}

#[async_trait]
impl QuotaCapability for GoogleAiUltraQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let raw_auth = self
            .platform
            .fs()
            .read_as_string(&self.auth_path)
            .await
            .map_err(|_| QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT))?;
        let credential = parse_pi_google_ai_ultra_auth(&raw_auth)?;

        let now = self.clock.now();
        let is_fresh = credential
            .expires_at
            .is_none_or(|expires| expires > now + TimeDelta::seconds(EXPIRY_SAFETY_MARGIN_SECONDS));

        if let Some(cached_token) = credential.access.filter(|_| is_fresh) {
            match self.fetch_quota(&cached_token).await {
                Ok(value) => return parse_google_ai_ultra_quota(&value, self.clock.now()),
                Err(err) if err.kind == QuotaErrorKind::NotLoggedIn => {
                    // 本地缓存 token 返回 401/403：尝试通过 `pi auth print-bearer-token` 刷新后重试一次。
                    let refreshed = self.refresh_bearer_token().await?;
                    if refreshed == cached_token {
                        return Err(QuotaError::with_detail(
                            QuotaErrorKind::NotLoggedIn,
                            RELOGIN_HINT,
                        ));
                    }
                    let value = self.fetch_quota(&refreshed).await.map_err(|retry_err| {
                        if retry_err.kind == QuotaErrorKind::NotLoggedIn {
                            QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT)
                        } else {
                            retry_err
                        }
                    })?;
                    return parse_google_ai_ultra_quota(&value, self.clock.now());
                }
                Err(err) => return Err(err),
            }
        }

        // access 缺失或已过有效期：走 `pi auth print-bearer-token` 自动刷新。
        let refreshed = self.refresh_bearer_token().await?;
        let value = self.fetch_quota(&refreshed).await.map_err(|err| {
            if err.kind == QuotaErrorKind::NotLoggedIn {
                QuotaError::with_detail(QuotaErrorKind::NotLoggedIn, RELOGIN_HINT)
            } else {
                err
            }
        })?;
        parse_google_ai_ultra_quota(&value, self.clock.now())
    }
}

fn round_one_decimal(value: f64) -> f64 {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn parse_epoch_timestamp(value: &Value) -> Option<DateTime<Utc>> {
    let raw = value.as_f64().filter(|v| v.is_finite() && *v > 0.0)?;
    if raw >= 1_000_000_000_000.0 {
        DateTime::from_timestamp_millis(raw.round() as i64)
    } else {
        DateTime::from_timestamp(raw.round() as i64, 0)
    }
}

fn slugify_model_id(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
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
        "model".to_string()
    } else {
        slug
    }
}
