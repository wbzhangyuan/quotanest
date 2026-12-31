//! Gemini App 额度读取与本机桥接快照协议。
//!
//! 消费级 `gemini.google.com/usage` 没有公开 API；配套本机浏览器扩展在用户浏览器内
//! 低频读取后，仅将纯数值窗口与档位写入 `<appData>/bridges/gemini-app-usage.json`。
//! 本模块只负责读写这份纯数值快照并翻译为 [`QuotaReading`]，绝不接触任何 Cookie 或 Token。

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, QuotaScope, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde::{Deserialize, Serialize};

/// 本机回环接收服务默认端口（仅绑定 `127.0.0.1`）。
pub const GEMINI_APP_BRIDGE_DEFAULT_PORT: u16 = 47835;

/// 桥接快照相对 `<appData>` 的子目录。
pub const GEMINI_APP_BRIDGE_DIR: &str = "bridges";

/// 桥接快照文件名。
pub const GEMINI_APP_BRIDGE_FILENAME: &str = "gemini-app-usage.json";

/// 覆盖快照文件路径的环境变量（供测试或自定义路径使用）。
pub const GEMINI_APP_BRIDGE_FILE_ENV: &str = "QUOTANEST_GEMINI_APP_BRIDGE_FILE";

/// Gemini App 声明的默认通用窗口 id，交给 core 的摘要计算作优先级。
pub const DEFAULT_WINDOW_IDS: &[&str] = &["gemini-app:five-hour", "gemini-app:weekly"];

/// 浏览器扩展推送的单条额度窗口。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiAppBridgePool {
    /// Google 内部窗口类型：`GXU_FIVE_HOURLY`、`GXU_WEEKLY`、`OVERAGE_CREDITS`。
    pub pool_type: String,
    /// 已用比例（`0.0..=1.0`；部分情况下若大于 1.0 且不超过 100.0 视为百分比自动归一化）。
    #[serde(default)]
    pub percentage_used: Option<f64>,
    /// RFC 3339 重置时间戳。
    #[serde(default)]
    pub window_refreshes_at: Option<String>,
}

/// 浏览器扩展推送并落盘的纯数值快照载荷。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiAppBridgePayload {
    /// 扩展完成抓取的 RFC 3339 UTC 时间。
    pub fetched_at: String,
    /// 订阅档位代码（如 `TIER1`、`TIER2`、`FREE`）。
    #[serde(default)]
    pub tier: Option<String>,
    /// 窗口列表。
    #[serde(default)]
    pub pools: Vec<GeminiAppBridgePool>,
    /// 最近一次抓取错误（无错误时为 `None`）。
    #[serde(default)]
    pub error: Option<String>,
    /// 是否明确处于未登录状态。
    #[serde(default)]
    pub signed_out: bool,
    /// 是否触发 HTTP 429 限流。
    #[serde(default)]
    pub rate_limited: bool,
}

impl GeminiAppBridgePayload {
    /// 校验基础字段合法性，拦截异常时间戳、超量窗口与非有限数值。
    pub fn validate(&self) -> Result<(), String> {
        let fetched = self.fetched_at.trim();
        if fetched.is_empty() {
            return Err("fetchedAt 不能为空".to_string());
        }
        DateTime::parse_from_rfc3339(fetched)
            .map_err(|_| "fetchedAt 不是合法的 RFC 3339 时间".to_string())?;
        if self.pools.len() > 32 {
            return Err("pools 数量超出上限".to_string());
        }
        for pool in &self.pools {
            if pool.pool_type.trim().is_empty() || pool.pool_type.len() > 64 {
                return Err("poolType 非法".to_string());
            }
            if let Some(pct) = pool.percentage_used
                && (!pct.is_finite() || !(0.0..=100.0).contains(&pct))
            {
                return Err(format!("{} 的 percentageUsed 超出有效范围", pool.pool_type));
            }
            if let Some(reset) = pool.window_refreshes_at.as_deref()
                && !reset.trim().is_empty()
                && DateTime::parse_from_rfc3339(reset.trim()).is_err()
            {
                return Err(format!(
                    "{} 的 windowRefreshesAt 不是合法的 RFC 3339 时间",
                    pool.pool_type
                ));
            }
        }
        if let Some(err) = self.error.as_deref()
            && err.len() > 512
        {
            return Err("error 文本过长".to_string());
        }
        if let Some(tier) = self.tier.as_deref()
            && tier.len() > 64
        {
            return Err("tier 文本过长".to_string());
        }
        Ok(())
    }
}

/// 计算本机桥接快照文件的标准路径。
pub fn bridge_snapshot_path(platform: &Arc<dyn Platform>) -> String {
    if let Some(overridden) = platform.environment().get(GEMINI_APP_BRIDGE_FILE_ENV)
        && !overridden.trim().is_empty()
    {
        return overridden.trim().to_string();
    }
    let paths = platform.paths();
    paths.join(&[
        paths.app_data(),
        GEMINI_APP_BRIDGE_DIR,
        GEMINI_APP_BRIDGE_FILENAME,
    ])
}

/// 原子写入桥接快照文件：先写同目录临时文件并刷新，再重命名覆盖，避免读到半截 JSON。
pub fn write_gemini_app_bridge_snapshot(
    path: &Path,
    payload: &GeminiAppBridgePayload,
) -> Result<(), String> {
    payload.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("创建桥接目录失败：{error}"))?;
    }
    let bytes = serde_json::to_vec_pretty(payload)
        .map_err(|error| format!("序列化桥接快照失败：{error}"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(GEMINI_APP_BRIDGE_FILENAME);
    let tmp_path = path.with_file_name(format!(".{file_name}.tmp.{}", std::process::id()));
    let mut file =
        fs::File::create(&tmp_path).map_err(|error| format!("创建临时快照文件失败：{error}"))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| {
            let _ = fs::remove_file(&tmp_path);
            format!("写入临时快照文件失败：{error}")
        })?;
    drop(file);
    fs::rename(&tmp_path, path).map_err(|error| {
        let _ = fs::remove_file(&tmp_path);
        format!("原子替换桥接快照失败：{error}")
    })
}

/// 把桥接快照 JSON 翻译为 [`QuotaReading`]。
pub fn parse_gemini_app_bridge_snapshot(
    text: &str,
    now: DateTime<Utc>,
) -> Result<QuotaReading, QuotaError> {
    let payload: GeminiAppBridgePayload = serde_json::from_str(text).map_err(|_| {
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "invalid bridge json")
    })?;

    if payload.signed_out {
        return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
    }
    if payload.rate_limited {
        return Err(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "rate limited (HTTP 429)",
        ));
    }
    if let Some(error) = payload
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let lower = error.to_ascii_lowercase();
        if lower.contains("not signed in")
            || lower.contains("signed out")
            || lower.contains("401")
            || lower.contains("403")
        {
            return Err(QuotaError::new(QuotaErrorKind::NotLoggedIn));
        }
        if lower.contains("429") || lower.contains("rate limit") {
            return Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                "rate limited (HTTP 429)",
            ));
        }
        return Err(QuotaError::with_detail(QuotaErrorKind::EngineFailed, error));
    }

    let observed_at = DateTime::parse_from_rfc3339(payload.fetched_at.trim())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or(now);

    let mut windows = Vec::new();
    for pool in &payload.pools {
        let Some(raw_used) = pool.percentage_used else {
            continue;
        };
        if !raw_used.is_finite() || raw_used < 0.0 {
            continue;
        }
        let resets_at = pool
            .window_refreshes_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc));

        // 归一化比例：官方 GraphQL 返回 0..=1 小数；若已过重置时间则归零。
        let mut used_percent = if raw_used <= 1.0 {
            raw_used * 100.0
        } else {
            raw_used
        }
        .clamp(0.0, 100.0);
        if resets_at.is_some_and(|reset| reset <= now) {
            used_percent = 0.0;
        }

        let (id, window_duration, scope) = match pool.pool_type.trim() {
            "GXU_FIVE_HOURLY" => (
                "five-hour".to_string(),
                Some(TimeDelta::hours(5)),
                QuotaScope::all(),
            ),
            "GXU_WEEKLY" => (
                "weekly".to_string(),
                Some(TimeDelta::days(7)),
                QuotaScope::all(),
            ),
            "BOUNDED_CAP_DAILY" => (
                "daily-cap".to_string(),
                Some(TimeDelta::days(1)),
                QuotaScope::model("daily-cap", Some("每日上限".to_string())),
            ),
            "OVERAGE_CREDITS" => (
                "overage-credits".to_string(),
                None,
                QuotaScope::model("overage-credits", Some("AI Credits 超额".to_string())),
            ),
            other => {
                let slug = slugify_pool_type(other);
                (
                    slug.clone(),
                    None,
                    QuotaScope::model(slug, Some(other.to_string())),
                )
            }
        };

        if !windows.iter().any(|existing: &RawWindow| existing.id == id) {
            windows.push(RawWindow {
                id,
                used_percent,
                resets_at,
                window_duration,
                scope,
            });
        }
    }

    if windows.is_empty() {
        return Err(QuotaError::new(QuotaErrorKind::NoPlanQuota));
    }

    // 通用主力窗口在前（5 小时先于每周），专项/超额窗口在后。
    windows.sort_by(|a, b| {
        let rank_a = u8::from(a.scope.model_family.is_some());
        let rank_b = u8::from(b.scope.model_family.is_some());
        let dur_a = a.window_duration.map_or(i64::MAX, |d| d.num_seconds());
        let dur_b = b.window_duration.map_or(i64::MAX, |d| d.num_seconds());
        rank_a
            .cmp(&rank_b)
            .then_with(|| dur_a.cmp(&dur_b))
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(QuotaReading {
        observed_at,
        windows,
        plan: normalize_tier(payload.tier.as_deref()),
        account_id: None,
        account_email: None,
    })
}

fn normalize_tier(tier: Option<&str>) -> Option<String> {
    let raw = tier?.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = match raw.to_ascii_uppercase().as_str() {
        "TIER1" | "PRO" | "AI_PRO" | "GOOGLE_AI_PRO" => "Google AI Pro".to_string(),
        "TIER2" | "ULTRA" | "AI_ULTRA" | "GOOGLE_AI_ULTRA" => "Google AI Ultra".to_string(),
        "TIER_NEON" => "Google AI (Neon)".to_string(),
        "PLUS" | "AI_PLUS" | "GOOGLE_AI_PLUS" => "Google AI Plus".to_string(),
        "FREE" | "TIER0" | "STANDARD" => "Free".to_string(),
        _ => raw.to_string(),
    };
    Some(normalized)
}

fn slugify_pool_type(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    let mut last_dash = false;
    for ch in raw.chars() {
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
        "pool".to_string()
    } else {
        slug
    }
}

/// Gemini App 额度读取能力：只读本机桥接快照文件。
pub struct GeminiAppQuota {
    platform: Arc<dyn Platform>,
    snapshot_path: String,
    clock: Arc<dyn Clock>,
}

impl GeminiAppQuota {
    /// 绑定快照路径、平台与时钟。
    pub fn new(platform: Arc<dyn Platform>, snapshot_path: String, clock: Arc<dyn Clock>) -> Self {
        Self {
            platform,
            snapshot_path,
            clock,
        }
    }
}

#[async_trait]
impl QuotaCapability for GeminiAppQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        let text = self
            .platform
            .fs()
            .read_as_string(&self.snapshot_path)
            .await
            .map_err(|_| QuotaError::new(QuotaErrorKind::NotLoggedIn))?;
        parse_gemini_app_bridge_snapshot(&text, self.clock.now())
    }
}
