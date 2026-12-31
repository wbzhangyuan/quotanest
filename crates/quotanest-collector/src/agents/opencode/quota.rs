//! OpenCode Go / Zen 额度查询：仅当本机配置了 OpenCode 官方凭据时自动查询余额。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::Value;

use crate::agents::json::{text_of, time_of};
use crate::recipes::{DEFAULT_HTTP_TIMEOUT, http_get_json};

pub const DEFAULT_WINDOW_IDS: &[&str] = &["opencode:plan"];

const OPENCODE_QUOTA_URL: &str = "https://opencode.ai/zen/v1/usage";

/// 解析 OpenCode 余额/额度 JSON。
pub fn parse_opencode_quota(value: &Value, now: DateTime<Utc>) -> Result<QuotaReading, QuotaError> {
    let Some(obj) = value.as_object() else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "invalid json",
        ));
    };
    let remaining_pct = if let Some(pct) = obj.get("remainingPercent").and_then(Value::as_f64) {
        pct
    } else if let Some(pct) = obj.get("usedPercent").and_then(Value::as_f64) {
        (100.0 - pct).clamp(0.0, 100.0)
    } else if let (Some(used), Some(limit)) = (
        obj.get("used").and_then(Value::as_f64),
        obj.get("limit").and_then(Value::as_f64),
    ) && limit > 0.0
    {
        ((limit - used) / limit * 100.0).clamp(0.0, 100.0)
    } else if let (Some(remaining), Some(total)) = (
        obj.get("remaining").and_then(Value::as_f64),
        obj.get("total").and_then(Value::as_f64),
    ) && total > 0.0
    {
        (remaining / total * 100.0).clamp(0.0, 100.0)
    } else {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    };

    let reset_at = time_of(obj.get("resetAt")).or_else(|| time_of(obj.get("reset_at")));
    let plan = text_of(obj.get("plan"));
    let account_email = text_of(obj.get("email"));

    Ok(QuotaReading {
        observed_at: now,
        windows: vec![RawWindow {
            id: "plan".to_string(),
            used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
            resets_at: reset_at,
            window_duration: None,
            scope: QuotaScope::all(),
        }],
        plan,
        account_id: account_email.clone(),
        account_email,
    })
}

pub struct OpenCodeQuota {
    platform: Arc<dyn Platform>,
    auth_file: Option<String>,
    clock: Arc<dyn Clock>,
}

impl OpenCodeQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        auth_file: Option<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            auth_file,
            clock,
        }
    }

    async fn read_token(&self) -> Option<String> {
        if let Some(key) = self.platform.environment().get("OPENCODE_API_KEY")
            && !key.trim().is_empty()
        {
            return Some(key.trim().to_string());
        }
        let path = self.auth_file.as_deref()?;
        let raw = self.platform.fs().read_as_string(path).await.ok()?;
        let json: Value = serde_json::from_str(&raw).ok()?;
        let entry = json.get("opencode").or_else(|| json.get("opencode-go"))?;
        text_of(entry.get("key"))
            .or_else(|| text_of(entry.get("access")))
            .or_else(|| text_of(entry.get("token")))
    }
}

#[async_trait]
impl QuotaCapability for OpenCodeQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let Some(token) = self.read_token().await else {
            return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
        };
        let auth_header = format!("Bearer {token}");
        let value = http_get_json(
            &self.platform,
            OPENCODE_QUOTA_URL,
            &[
                ("Authorization", &auth_header),
                ("Accept", "application/json"),
            ],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;
        parse_opencode_quota(&value, self.clock.now())
    }
}
