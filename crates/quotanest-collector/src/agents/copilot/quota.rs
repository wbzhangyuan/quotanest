//! GitHub Copilot 额度查询：复用本机已登录的 `gh` CLI 调用
//! `gh api /copilot_internal/user`，解析各额度快照的剩余百分比与重置时间。

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::{Map, Value};

use crate::agents::json::{text_of, time_of};
use crate::recipes::{DEFAULT_HTTP_TIMEOUT, run_command_with_stdin};

/// 默认优先展示窗口 id。
pub const DEFAULT_WINDOW_IDS: &[&str] = &[
    "copilot:premium_interactions",
    "copilot:chat",
    "copilot:completions",
];

/// 解析 `gh api /copilot_internal/user` 返回的 JSON。
pub fn parse_copilot_user_quota(
    body: &str,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let root: Value = serde_json::from_str(body)
        .map_err(|_| QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid json"))?;
    let Some(obj) = root.as_object() else {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "not object",
        ));
    };

    let reset_at = parse_reset_date(obj);
    let plan = text_of(obj.get("copilot_plan")).or_else(|| text_of(obj.get("access_type_sku")));
    let account_id = text_of(obj.get("login"))
        .or_else(|| obj.get("id").and_then(Value::as_i64).map(|v| v.to_string()));
    let window_duration = Some(TimeDelta::days(30));

    let mut windows = Vec::new();
    if let Some(snapshots) = obj.get("quota_snapshots").and_then(Value::as_object) {
        let ordered = [
            ("premium_interactions", "高级请求", None),
            ("chat", "对话额度", Some("chat")),
            ("completions", "补全额度", Some("completions")),
        ];
        for (key, label, family) in ordered {
            let Some(snap) = snapshots.get(key).and_then(Value::as_object) else {
                continue;
            };
            let unlimited = snap
                .get("unlimited")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let has_quota = snap
                .get("has_quota")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let entitlement = snap
                .get("entitlement")
                .and_then(Value::as_f64)
                .unwrap_or(0.0);
            if !unlimited && (!has_quota || entitlement <= 0.0) {
                continue;
            }
            let remaining_pct = if unlimited {
                100.0
            } else if let Some(pct) = snap.get("percent_remaining").and_then(Value::as_f64) {
                pct
            } else if let Some(rem) = snap.get("remaining").and_then(Value::as_f64)
                && entitlement > 0.0
            {
                (rem / entitlement) * 100.0
            } else {
                continue;
            };
            let scope = if windows.is_empty() && family.is_none() {
                QuotaScope::all()
            } else if windows.is_empty() {
                // 免费版无 premium_interactions 时将首个有效窗口升为通用主窗口。
                QuotaScope::all()
            } else {
                QuotaScope::model(family.unwrap_or(key), Some(label.to_string()))
            };
            windows.push(RawWindow {
                id: key.to_string(),
                used_percent: (100.0 - remaining_pct).clamp(0.0, 100.0),
                resets_at: reset_at,
                window_duration,
                scope,
            });
        }
    }

    if windows.is_empty()
        && let (Some(limited), Some(monthly)) = (
            obj.get("limited_user_quotas").and_then(Value::as_object),
            obj.get("monthly_quotas").and_then(Value::as_object),
        )
    {
        for (key, label) in [("chat", "对话额度"), ("completions", "补全额度")] {
            if let (Some(rem), Some(total)) = (
                limited.get(key).and_then(Value::as_f64),
                monthly.get(key).and_then(Value::as_f64),
            ) && total > 0.0
            {
                let scope = if windows.is_empty() {
                    QuotaScope::all()
                } else {
                    QuotaScope::model(key, Some(label.to_string()))
                };
                windows.push(RawWindow {
                    id: key.to_string(),
                    used_percent: (100.0 - (rem / total) * 100.0).clamp(0.0, 100.0),
                    resets_at: reset_at,
                    window_duration,
                    scope,
                });
            }
        }
    }

    if windows.is_empty() {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    Ok(QuotaReading {
        observed_at: now,
        windows,
        plan,
        account_id,
        account_email: None,
    })
}

fn parse_reset_date(obj: &Map<String, Value>) -> Option<DateTime<Utc>> {
    if let Some(dt) = time_of(obj.get("quota_reset_date_utc")) {
        return Some(dt);
    }
    let raw = text_of(obj.get("quota_reset_date"))
        .or_else(|| text_of(obj.get("limited_user_reset_date")))?;
    let date = chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    Some(date.and_hms_opt(0, 0, 0)?.and_utc())
}

/// 通过 `gh api /copilot_internal/user` 查询 GitHub Copilot 额度。
pub struct CopilotQuota {
    platform: Arc<dyn Platform>,
    gh_executable: String,
    clock: Arc<dyn Clock>,
}

impl CopilotQuota {
    pub fn new(
        platform: Arc<dyn Platform>,
        gh_executable: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            gh_executable: gh_executable.into(),
            clock,
        }
    }
}

#[async_trait]
impl QuotaCapability for CopilotQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let args = vec!["api".to_string(), "/copilot_internal/user".to_string()];
        let output = run_command_with_stdin(
            &self.platform,
            &self.gh_executable,
            &args,
            &[],
            DEFAULT_HTTP_TIMEOUT,
        )
        .await?;

        if output.exit_code != 0 {
            let lower = output.stderr.to_ascii_lowercase();
            if lower.contains("401") || lower.contains("403") || lower.contains("not logged") {
                return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
            }
            if lower.contains("404") {
                return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
            }
            if lower.contains("429") || lower.contains("rate limit") {
                return Err(QuotaError::with_detail(
                    QuotaErrorKind::EngineFailed,
                    "rate limited",
                ));
            }
            return Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                "gh api failed",
            ));
        }

        parse_copilot_user_quota(&output.stdout, self.clock.now())
    }
}
