//! Codex 的额度能力：拉起 `codex app-server`，走 JSON-RPC 问 `account/rateLimits/read`
//! 与 `account/read`，把结果翻成 [`QuotaReading`]。
//!
//! 信封那层（启动、握手、id 分配、超时、杀进程）全在 [`RpcQuota`] 配方里，本文件
//! 只负责 Codex 自家的方法名与字段名，以及一个纯函数 [`parse_codex_rate_limits`]。
//!
//! 三点形状：能力对象持 `Arc<dyn Platform>` 而不是 `ProcessRunner`
//! （`Platform::processes()` 返回借用，持不住，与 [`RpcQuota`] 同一条理由）；
//! 时钟由 adapter 传进来，没有缺省；
//! [`parse_codex_rate_limits`] 返回 [`QuotaReading`] 而不是 `Result`——它从不失败，
//! 不该用 `Result` 把「可能失败」写进签名，接给配方的 `RpcParse` 时在闭包里包一层 `Ok`。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::{QuotaError, QuotaReading, RawWindow};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::{Map, Value, json};

use crate::agents::json::text_of;
use crate::recipes::{RpcCall, RpcQuota};

/// 必选调用：读速率限制。
const RATE_LIMITS_METHOD: &str = "account/rateLimits/read";

/// 可选调用：读账号信息，只用来兜底 plan 与账号标识。
const ACCOUNT_METHOD: &str = "account/read";

/// Codex 自己那个「默认桶」的 limitId。它的槽位不加前缀，本地窗口 id 直接是
/// `primary` / `secondary`（归一化后成 `codex:primary`）。
const DEFAULT_LIMIT_ID: &str = "codex";

/// 一个桶里的两个槽，顺序固定：primary 在前。
const SLOTS: [&str; 2] = ["primary", "secondary"];

/// 数据目录的环境变量名，同时进子进程的环境——引擎据此找认证信息。
const CODEX_HOME_ENV: &str = "CODEX_HOME";

/// Codex 的 [`QuotaCapability`]：把参数填给 [`RpcQuota`]。
///
/// `codex_home` 既是子进程的工作目录，也进环境变量 `CODEX_HOME`。`clock` 是观测时间
/// 的来源，测试里用固定时钟。`timeout` 与 `optional_grace` 透传给 [`RpcQuota`]：
/// app-server 冷启动慢时调大前者，测试里把后者调小。
pub struct CodexQuota {
    inner: RpcQuota,
}

impl CodexQuota {
    /// 必填项在参数表上；带默认值的 `timeout` 与 `optionalGrace` 用下面的 `with_*`
    /// 追加，默认值（30 秒 / 2 秒）由 [`RpcQuota`] 给。
    pub fn new(
        platform: Arc<dyn Platform>,
        executable: impl Into<String>,
        codex_home: impl Into<String>,
        environment: BTreeMap<String, String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let codex_home = codex_home.into();
        let mut environment = environment;
        environment.insert(CODEX_HOME_ENV.to_string(), codex_home.clone());

        let inner = RpcQuota::new(
            platform,
            executable,
            vec![
                "app-server".to_string(),
                "--listen".to_string(),
                "stdio://".to_string(),
            ],
            RpcCall::new("initialize").with_params(handshake_params()),
            vec![
                RpcCall::new(RATE_LIMITS_METHOD),
                RpcCall::new(ACCOUNT_METHOD).optional(),
            ],
            Arc::new(|results, now| Ok(parse_codex_rate_limits(results, now))),
            clock,
        )
        .with_after_handshake("initialized")
        .with_working_directory(codex_home)
        .with_environment(environment);

        Self { inner }
    }

    /// 必选调用全部答复后，再等可选调用多久。
    #[must_use]
    pub fn with_optional_grace(mut self, optional_grace: Duration) -> Self {
        self.inner = self.inner.with_optional_grace(optional_grace);
        self
    }
}

#[async_trait]
impl QuotaCapability for CodexQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        self.inner.read().await
    }
}

/// 握手的 `params`：Codex 要求 `clientInfo`。
fn handshake_params() -> Map<String, Value> {
    json!({
        "clientInfo": {"name": "quotanest", "title": "QuotaNest", "version": "0.1.0"},
    })
    .as_object()
    .cloned()
    .expect("字面量写的是对象")
}

/// 把 `account/rateLimits/read`（必到）与 `account/read`（可缺席）的 result 翻成读数。
///
/// 桶的来源：`rateLimitsByLimitId`（limitId → 桶）存在且非空就以它为准，否则把
/// `rateLimits` 当作单独一个桶，limitId 取它的 `limitId` 字段、缺失用
/// [`DEFAULT_LIMIT_ID`]。
///
/// 每个桶的 `primary` / `secondary` 各成一个窗口，缺 `usedPercent` 的槽跳过。
/// 窗口顺序：[`DEFAULT_LIMIT_ID`] 桶在前，其余按 limitId 升序，桶内 primary 先。
///
/// plan 取各桶 `planType` 里第一个非空值，否则退 `account/read` 的
/// `account.planType`；accountId 取 `rateLimits/read` 结果顶层的 `accountId`，
/// 缺失退 `account.email` 的小写；accountEmail 取 `account.email` 原样，不转小写。
///
/// **空串一律当作缺席**：账号标识多一个空 `@` 会让采样 id 与告警键跟着变，
/// 迁移后认不出旧键、已发过的告警重发一遍。
pub fn parse_codex_rate_limits(
    results: &BTreeMap<String, Map<String, Value>>,
    now: DateTime<Utc>,
) -> QuotaReading {
    let empty = Map::new();
    let rate_limits = results.get(RATE_LIMITS_METHOD).unwrap_or(&empty);
    let account = object_or_empty(results.get(ACCOUNT_METHOD).and_then(|it| it.get("account")));

    let buckets = buckets_of(rate_limits);
    let limit_ids = sorted_limit_ids(buckets.keys());

    let mut windows = Vec::new();
    for limit_id in &limit_ids {
        let bucket = &buckets[limit_id];
        for slot in SLOTS {
            if let Some(window) = window_of(limit_id, slot, &object_or_empty(bucket.get(slot))) {
                windows.push(window);
            }
        }
    }

    QuotaReading {
        observed_at: now,
        windows,
        plan: plan_of(&buckets, &limit_ids).or_else(|| text_of(account.get("planType"))),
        account_id: text_of(rate_limits.get("accountId"))
            .or_else(|| text_of(account.get("email")).map(|email| email.to_lowercase())),
        // 邮箱原样出口，不转小写：转小写只是账号标识兜底的归一化手段。
        account_email: text_of(account.get("email")),
    }
}

/// limitId → 桶。`rateLimitsByLimitId` 优先；它缺席或为空时退 `rateLimits` 单桶。
fn buckets_of(rate_limits: &Map<String, Value>) -> BTreeMap<String, Map<String, Value>> {
    let by_limit_id = object_or_empty(rate_limits.get("rateLimitsByLimitId"));
    if !by_limit_id.is_empty() {
        return by_limit_id
            .into_iter()
            .map(|(key, value)| (key, object_or_empty(Some(&value))))
            .collect();
    }
    let single = object_or_empty(rate_limits.get("rateLimits"));
    if single.is_empty() {
        return BTreeMap::new();
    }
    let limit_id = text_of(single.get("limitId")).unwrap_or_else(|| DEFAULT_LIMIT_ID.to_string());
    BTreeMap::from([(limit_id, single)])
}

/// 排序：[`DEFAULT_LIMIT_ID`] 永远在最前，其余按字典序升序。
///
/// 入参已经是 [`BTreeMap`] 的键（升序），这里只需把默认桶提到最前。
fn sorted_limit_ids<'a>(ids: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut ids: Vec<String> = ids.cloned().collect();
    ids.sort_by(|a, b| {
        if a == b {
            return std::cmp::Ordering::Equal;
        }
        if a == DEFAULT_LIMIT_ID {
            return std::cmp::Ordering::Less;
        }
        if b == DEFAULT_LIMIT_ID {
            return std::cmp::Ordering::Greater;
        }
        a.cmp(b)
    });
    ids
}

/// 一个槽翻一个窗口；没有 `usedPercent` 就不是一个可用窗口，返回 `None`。
/// 字段不是数字时按缺失处理：一个脏槽只丢它自己，不让整次取数报废。
fn window_of(limit_id: &str, slot: &str, raw: &Map<String, Value>) -> Option<RawWindow> {
    let used_percent = number(raw.get("usedPercent"))?;
    let window_minutes = number(raw.get("windowDurationMins")).map(to_int);
    let resets_at_seconds = number(raw.get("resetsAt")).map(to_int);
    Some(RawWindow {
        // Codex 给的是秒级 epoch。
        resets_at: resets_at_seconds.and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        window_duration: window_minutes.and_then(TimeDelta::try_minutes),
        // 默认桶的槽位不加前缀，归一化时才补上 `codex:`。
        ..RawWindow::new(
            if limit_id == DEFAULT_LIMIT_ID {
                slot.to_string()
            } else {
                format!("{limit_id}:{slot}")
            },
            used_percent,
        )
    })
}

/// 按窗口顺序找第一个非空 `planType`。
fn plan_of(buckets: &BTreeMap<String, Map<String, Value>>, limit_ids: &[String]) -> Option<String> {
    limit_ids
        .iter()
        .find_map(|limit_id| text_of(buckets[limit_id].get("planType")))
}

/// 把一个 JSON 值当对象读；不是对象（含 null、缺席）时当空对象。
fn object_or_empty(value: Option<&Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(object)) => object.clone(),
        _ => Map::new(),
    }
}

/// 数字字段：不是数字（含 bool、字符串、null、缺席）一律当缺失。
fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64)
}

/// 向零截断，不四舍五入。
fn to_int(value: f64) -> i64 {
    value as i64
}
