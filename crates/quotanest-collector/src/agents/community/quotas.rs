//! 主流商业模型 CLI 的官方余额/套餐额度查询（DeepSeek、Kimi / Moonshot、GLM / ZCode）。
//!
//! 全部复用 [`http_get_json`]，认证头经 `curl --config -` 标准输入传递，命令行不暴露密钥。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::Value;

use crate::agents::json::{text_of, time_of};
use crate::recipes::{DEFAULT_HTTP_TIMEOUT, http_get_json};

pub const DEEPSEEK_WINDOW_IDS: &[&str] = &["deepseek:balance"];
pub const KIMI_WINDOW_IDS: &[&str] = &["kimi:balance"];
pub const GLM_WINDOW_IDS: &[&str] = &["glm:quota"];

// ============================= DeepSeek =============================

const DEEPSEEK_BALANCE_URL: &str = "https://api.deepseek.com/user/balance";

/// 解析 `GET https://api.deepseek.com/user/balance` 响应。
pub fn parse_deepseek_balance(
    value: &Value,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let Some(obj) = value.as_object() else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "invalid json",
        ));
    };
    let available = obj
        .get("is_available")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let infos = obj
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| QuotaError::new(QuotaErrorKind::NoPlanQuota))?;
    let first = infos
        .first()
        .and_then(Value::as_object)
        .ok_or_else(|| QuotaError::new(QuotaErrorKind::NoPlanQuota))?;

    let total_balance = parse_number_or_str(first.get("total_balance")).unwrap_or(0.0);
    let currency = text_of(first.get("currency")).unwrap_or_else(|| "CNY".to_string());
    let remaining_pct: f64 = if !available || total_balance <= 0.0 {
        0.0
    } else {
        100.0
    };

    Ok(QuotaReading {
        observed_at: now,
        windows: vec![RawWindow {
            id: "balance".to_string(),
            used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
            resets_at: None,
            window_duration: None,
            scope: QuotaScope::all(),
        }],
        plan: Some(format!("{total_balance:.2} {currency}")),
        account_id: None,
        account_email: None,
    })
}

pub struct DeepSeekQuota {
    platform: Arc<dyn Platform>,
    clock: Arc<dyn Clock>,
}

impl DeepSeekQuota {
    pub fn new(platform: Arc<dyn Platform>, clock: Arc<dyn Clock>) -> Self {
        Self { platform, clock }
    }
}

#[async_trait]
impl QuotaCapability for DeepSeekQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let Some(key) = self
            .platform
            .environment()
            .get("DEEPSEEK_API_KEY")
            .filter(|v| !v.trim().is_empty())
        else {
            return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
        };
        let auth = format!("Bearer {}", key.trim());
        let value = http_get_json(
            &self.platform,
            DEEPSEEK_BALANCE_URL,
            &[("Authorization", &auth), ("Accept", "application/json")],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;
        parse_deepseek_balance(&value, self.clock.now())
    }
}

// ============================= Kimi / Moonshot =============================

const KIMI_BALANCE_URL: &str = "https://api.moonshot.cn/v1/users/me/balance";

/// 解析 Moonshot / Kimi 余额接口响应。
pub fn parse_kimi_balance(value: &Value, now: DateTime<Utc>) -> Result<QuotaReading, QuotaError> {
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .or_else(|| value.as_object())
        .ok_or_else(|| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid json"))?;
    let available = parse_number_or_str(data.get("available_balance"))
        .or_else(|| parse_number_or_str(data.get("cash_balance")))
        .ok_or_else(|| QuotaError::new(QuotaErrorKind::NoPlanQuota))?;
    let remaining_pct: f64 = if available > 0.0 { 100.0 } else { 0.0 };

    Ok(QuotaReading {
        observed_at: now,
        windows: vec![RawWindow {
            id: "balance".to_string(),
            used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
            resets_at: None,
            window_duration: None,
            scope: QuotaScope::all(),
        }],
        plan: Some(format!("Kimi ¥{available:.2}")),
        account_id: None,
        account_email: None,
    })
}

pub struct KimiQuota {
    platform: Arc<dyn Platform>,
    config_file: Option<String>,
    clock: Arc<dyn Clock>,
}

impl KimiQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        config_file: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            config_file,
            clock,
        }
    }

    async fn read_key(&self) -> Option<String> {
        for var in ["KIMI_API_KEY", "MOONSHOT_API_KEY"] {
            if let Some(key) = self.platform.environment().get(var)
                && !key.trim().is_empty()
            {
                return Some(key.trim().to_string());
            }
        }
        let path = self.config_file.as_deref()?;
        let raw = self.platform.fs().read_as_string(path).await.ok()?;
        extract_toml_api_key(&raw)
    }
}

#[async_trait]
impl QuotaCapability for KimiQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let Some(key) = self.read_key().await else {
            return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
        };
        let auth = format!("Bearer {key}");
        let value = http_get_json(
            &self.platform,
            KIMI_BALANCE_URL,
            &[("Authorization", &auth), ("Accept", "application/json")],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;
        parse_kimi_balance(&value, self.clock.now())
    }
}

// ============================= GLM / ZCode =============================

const GLM_QUOTA_URL: &str = "https://open.bigmodel.cn/api/monitor/usage/quota/limit";

/// 解析智谱 GLM Coding Plan 额度接口响应。
pub fn parse_glm_quota(value: &Value, now: DateTime<Utc>) -> Result<QuotaReading, QuotaError> {
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .or_else(|| value.as_object())
        .ok_or_else(|| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid json"))?;
    let limits = data
        .get("limits")
        .and_then(Value::as_array)
        .ok_or_else(|| QuotaError::new(QuotaErrorKind::NoPlanQuota))?;

    let mut windows = Vec::new();
    for (idx, item) in limits.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let remaining_pct = if let Some(used_pct) = obj.get("percentage").and_then(Value::as_f64) {
            (100.0 - used_pct).clamp(0.0, 100.0)
        } else if let (Some(rem), Some(total)) = (
            obj.get("remaining").and_then(Value::as_f64),
            obj.get("usage").and_then(Value::as_f64),
        ) && total > 0.0
        {
            (rem / total * 100.0).clamp(0.0, 100.0)
        } else {
            continue;
        };
        let kind = text_of(obj.get("type")).unwrap_or_else(|| format!("window-{idx}"));
        let label = match kind.as_str() {
            "TOKENS_LIMIT" => "5 小时额度".to_string(),
            "TIME_LIMIT" => "月度额度".to_string(),
            _ => kind.clone(),
        };
        let reset_at = time_of(obj.get("nextResetTime")).or_else(|| {
            obj.get("nextResetTime")
                .and_then(Value::as_i64)
                .and_then(DateTime::from_timestamp_millis)
        });
        let scope = if windows.is_empty() {
            QuotaScope::all()
        } else {
            QuotaScope::model(kind.to_ascii_lowercase(), Some(label.clone()))
        };
        windows.push(RawWindow {
            id: if windows.is_empty() {
                "quota".to_string()
            } else {
                kind.to_ascii_lowercase()
            },
            used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
            resets_at: reset_at,
            window_duration: None,
            scope,
        });
    }

    if windows.is_empty() {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    Ok(QuotaReading {
        observed_at: now,
        windows,
        plan: text_of(data.get("plan")).or_else(|| Some("GLM Coding Plan".to_string())),
        account_id: None,
        account_email: None,
    })
}

pub struct GlmQuota {
    platform: Arc<dyn Platform>,
    clock: Arc<dyn Clock>,
}

impl GlmQuota {
    pub fn new(platform: Arc<dyn Platform>, clock: Arc<dyn Clock>) -> Self {
        Self { platform, clock }
    }
}

#[async_trait]
impl QuotaCapability for GlmQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let key = ["GLM_API_KEY", "ZHIPU_API_KEY"]
            .into_iter()
            .find_map(|var| {
                self.platform
                    .environment()
                    .get(var)
                    .filter(|v| !v.trim().is_empty())
                    .map(|v| v.trim().to_string())
            });
        let Some(key) = key else {
            return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
        };
        let auth = format!("Bearer {key}");
        let value = http_get_json(
            &self.platform,
            GLM_QUOTA_URL,
            &[("Authorization", &auth), ("Accept", "application/json")],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;
        parse_glm_quota(&value, self.clock.now())
    }
}

fn parse_number_or_str(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn extract_toml_api_key(toml: &str) -> Option<String> {
    for line in toml.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("api_key") {
            let rest = rest.trim_start();
            if let Some(val) = rest.strip_prefix('=') {
                let cleaned = val.trim().trim_matches(['"', '\'']).trim();
                if !cleaned.is_empty() {
                    return Some(cleaned.to_string());
                }
            }
        }
    }
    None
}
