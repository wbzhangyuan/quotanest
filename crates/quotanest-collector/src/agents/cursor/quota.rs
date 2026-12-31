//! Cursor 额度查询：只读打开本机 `state.vscdb` 获取当前登录凭据，
//! 通过 `curl --config -` 请求 `https://cursor.com/api/usage-summary`。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::agents::json::{text_of, time_of};
use crate::recipes::{DEFAULT_HTTP_TIMEOUT, http_get_json};

pub const DEFAULT_WINDOW_IDS: &[&str] = &["cursor:plan"];

const CURSOR_USAGE_URL: &str = "https://cursor.com/api/usage-summary";

/// 解析 `https://cursor.com/api/usage-summary` 返回的 JSON。
pub fn parse_cursor_usage_summary(
    value: &Value,
    email: Option<String>,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let Some(obj) = value.as_object() else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "invalid json",
        ));
    };

    let reset_at = time_of(obj.get("billingCycleEnd"));
    let plan = text_of(obj.get("membershipType")).or_else(|| text_of(obj.get("plan")));
    let mut windows = Vec::new();

    if let Some(plan_usage) = obj
        .get("individualUsage")
        .and_then(|v| v.get("plan"))
        .and_then(Value::as_object)
    {
        let remaining_pct = if let Some(pct) = plan_usage
            .get("totalPercentUsed")
            .and_then(Value::as_f64)
            .or_else(|| plan_usage.get("apiPercentUsed").and_then(Value::as_f64))
        {
            (100.0 - pct).clamp(0.0, 100.0)
        } else if let (Some(used), Some(limit)) = (
            plan_usage.get("used").and_then(Value::as_f64),
            plan_usage.get("limit").and_then(Value::as_f64),
        ) && limit > 0.0
        {
            ((limit - used) / limit * 100.0).clamp(0.0, 100.0)
        } else if let (Some(remaining), Some(limit)) = (
            plan_usage.get("remaining").and_then(Value::as_f64),
            plan_usage.get("limit").and_then(Value::as_f64),
        ) && limit > 0.0
        {
            (remaining / limit * 100.0).clamp(0.0, 100.0)
        } else {
            return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
        };

        windows.push(RawWindow {
            id: "plan".to_string(),
            used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
            resets_at: reset_at,
            window_duration: Some(TimeDelta::days(30)),
            scope: QuotaScope::all(),
        });
    }

    if windows.is_empty() {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    Ok(QuotaReading {
        observed_at: now,
        windows,
        plan,
        account_id: email.clone(),
        account_email: email,
    })
}

/// 从只读 `state.vscdb` 中读取 Cursor 登录 Token 与缓存邮箱。
pub fn read_cursor_auth_from_vscdb(db_path: &str) -> Option<(String, Option<String>)> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));

    let query_item = |key: &str| -> Option<String> {
        conn.query_row("SELECT value FROM ItemTable WHERE key = ?1", [key], |row| {
            row.get::<_, String>(0)
        })
        .ok()
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
    };

    let token = query_item("cursorAuth/accessToken")?;
    let email = query_item("cursorAuth/cachedEmail");
    Some((token, email))
}

pub struct CursorQuota {
    platform: Arc<dyn Platform>,
    vscdb_path: String,
    clock: Arc<dyn Clock>,
}

impl CursorQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        vscdb_path: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            vscdb_path: vscdb_path.into(),
            clock,
        }
    }
}

#[async_trait]
impl QuotaCapability for CursorQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let db_path = self.vscdb_path.clone();
        let auth = tokio::task::spawn_blocking(move || read_cursor_auth_from_vscdb(&db_path))
            .await
            .ok()
            .flatten();
        let Some((token, email)) = auth else {
            return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
        };

        let cookie = format!("WorkosCursorSessionToken={token}");
        let bearer = format!("Bearer {token}");
        let value = http_get_json(
            &self.platform,
            CURSOR_USAGE_URL,
            &[
                ("Cookie", &cookie),
                ("Authorization", &bearer),
                ("Accept", "application/json"),
            ],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;
        parse_cursor_usage_summary(&value, email, self.clock.now())
    }
}
