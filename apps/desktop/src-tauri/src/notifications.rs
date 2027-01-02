//! QuotaNest 宿主预警与通知中心。
//!
//! 统一承接两类通知来源：
//! 1. 宿主内建采集管线（`TauriOutlet::emit` 收到的 `QuotaLow` / `QuotaExhausted`）；
//! 2. 已授权插件通过公共 API 1.5（`notifications.send` 或后台 `host-notify` 事件）发起的通知。
//!
//! 全部平台差异收口在 `platform.rs`，本模块不包含任何 `cfg` 判断，且锁从不跨 `await`。

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::Utc;
use quotanest_protocol::messages::{HudEvent, HudEventKind};
use tauri::{AppHandle, Emitter, Manager};

use crate::platform::NativeNotificationStatus;
use crate::types::{
    DesktopPreferences, DesktopSettings, NotificationAccess, NotificationChannelInfo,
    NotificationDispatchResult, NotificationPreferences, NotificationRecord, NotificationRequest,
    NotificationSeverity, NotificationStatus,
};

/// 通知状态广播事件名；宿主前端与已声明 `notifications.read` 的插件共用。
pub const EVENT_NOTIFICATIONS_STATUS: &str = "notifications-status";

/// 单个插件在 60 秒窗口内最多投递的通知数，防止异常插件刷屏。
pub const MAX_PLUGIN_NOTIFICATIONS_PER_MINUTE: usize = 10;

/// 内存内保留的最近通知记录上限（仅存摘要，不含会话正文或路径）。
const MAX_RECENT_RECORDS: usize = 20;

/// 校验插件或宿主提交的通知请求。
pub fn validate_request(request: &NotificationRequest) -> Result<(), String> {
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err("通知标题须为 1 至 120 个字符".into());
    }
    if request.body.chars().count() > 500 {
        return Err("通知正文不能超过 500 个字符".into());
    }
    if request
        .dedupe_key
        .as_ref()
        .is_some_and(|key| key.trim().is_empty() || key.len() > 128)
    {
        return Err("通知去重键长度须为 1 至 128 字节".into());
    }
    if request.cooldown_minutes.is_some_and(|minutes| minutes == 0) {
        return Err("推送冷却间隔必须为至少 1 分钟的整数".into());
    }
    Ok(())
}

/// 校验并归一化宿主通知偏好。
pub fn normalize_preferences(
    mut options: NotificationPreferences,
) -> Result<NotificationPreferences, String> {
    let mut muted = BTreeSet::new();
    for id in options.muted_plugins {
        let trimmed = id.trim().to_string();
        if !zyglance_plugin_sdk::valid_id(&trimmed) {
            return Err("静音插件列表包含无效插件标识".into());
        }
        muted.insert(trimmed);
    }
    options.muted_plugins = muted.into_iter().collect();
    Ok(options)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchDecision {
    Deliver {
        cooldown: Duration,
        dedupe_key: Option<String>,
    },
    Suppress(String),
}

/// 通知引擎的纯内存状态：冷却表、突发频控、最近记录与最近一次本机通道探测结果。
pub struct NotificationEngine {
    cooldowns: BTreeMap<(String, String), (Instant, NotificationSeverity)>,
    bursts: BTreeMap<String, VecDeque<Instant>>,
    recent: VecDeque<NotificationRecord>,
    sequence: u64,
    native_status: NativeNotificationStatus,
}

impl Default for NotificationEngine {
    fn default() -> Self {
        Self {
            cooldowns: BTreeMap::new(),
            bursts: BTreeMap::new(),
            recent: VecDeque::new(),
            sequence: 0,
            native_status: NativeNotificationStatus {
                supported: false,
                access: NotificationAccess::Unsupported,
                error: None,
            },
        }
    }
}

impl NotificationEngine {
    pub fn update_native_status(&mut self, status: NativeNotificationStatus) {
        self.native_status = status;
    }

    pub fn next_id(&mut self, source: &str) -> String {
        self.sequence = self.sequence.wrapping_add(1);
        format!("quotanest-{source}-{}", self.sequence)
    }

    /// 结合全局偏好、静音表、冷却期与每插件突发频控判断本次是否允许投递。
    pub fn evaluate(
        &mut self,
        source: &str,
        request: &NotificationRequest,
        preferences: &DesktopPreferences,
        now: Instant,
    ) -> DispatchDecision {
        if !preferences.message_push_enabled {
            return DispatchDecision::Suppress("全局预警通知已关闭".into());
        }
        if !preferences.notifications.native_enabled {
            return DispatchDecision::Suppress("本机系统通知通道已关闭".into());
        }
        if preferences
            .notifications
            .muted_plugins
            .iter()
            .any(|id| id == source)
        {
            return DispatchDecision::Suppress("该功能通知已静音".into());
        }

        let minutes = request
            .cooldown_minutes
            .unwrap_or(preferences.message_push_interval_minutes)
            .max(1);
        let cooldown = Duration::from_secs(u64::from(minutes) * 60);

        if let Some(key) = request.dedupe_key.as_deref()
            && let Some((last_at, last_severity)) =
                self.cooldowns.get(&(source.to_string(), key.to_string()))
        {
            // 升级到 Critical（如额度从偏低降至耗尽）允许突破非 Critical 冷却。
            let escalated = request.severity == NotificationSeverity::Critical
                && *last_severity != NotificationSeverity::Critical;
            if !escalated && now.saturating_duration_since(*last_at) < cooldown {
                return DispatchDecision::Suppress("推送冷却期内已合并".into());
            }
        }

        let window = Duration::from_secs(60);
        let queue = self.bursts.entry(source.to_string()).or_default();
        while queue
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= window)
        {
            queue.pop_front();
        }
        if queue.len() >= MAX_PLUGIN_NOTIFICATIONS_PER_MINUTE {
            return DispatchDecision::Suppress("通知触发过于频繁，已暂时限流".into());
        }

        DispatchDecision::Deliver {
            cooldown,
            dedupe_key: request.dedupe_key.clone(),
        }
    }

    /// 投递成功后更新冷却表与频控窗口。
    pub fn mark_delivered(
        &mut self,
        source: &str,
        dedupe_key: Option<&str>,
        severity: NotificationSeverity,
        now: Instant,
    ) {
        if let Some(key) = dedupe_key {
            self.cooldowns
                .insert((source.to_string(), key.to_string()), (now, severity));
            // 防止无限增长：保留最近 256 个去重键。
            if self.cooldowns.len() > 256
                && let Some(oldest_key) = self
                    .cooldowns
                    .iter()
                    .min_by_key(|(_, (at, _))| *at)
                    .map(|(k, _)| k.clone())
            {
                self.cooldowns.remove(&oldest_key);
            }
        }
        self.bursts
            .entry(source.to_string())
            .or_default()
            .push_back(now);
    }

    /// 记入最近通知历史（倒序，最新在最前）。
    pub fn push_record(&mut self, record: NotificationRecord) {
        self.recent.push_front(record);
        while self.recent.len() > MAX_RECENT_RECORDS {
            self.recent.pop_back();
        }
    }

    pub fn build_status(&self, preferences: &DesktopPreferences) -> NotificationStatus {
        let native_available = self.native_status.supported;
        NotificationStatus {
            enabled: preferences.message_push_enabled,
            default_interval_minutes: preferences.message_push_interval_minutes,
            native_enabled: preferences.notifications.native_enabled,
            platform_supported: native_available,
            access: self.native_status.access,
            muted_plugins: preferences.notifications.muted_plugins.clone(),
            channels: vec![
                NotificationChannelInfo {
                    id: "native".into(),
                    label: "本机系统通知".into(),
                    available: native_available,
                    enabled: preferences.notifications.native_enabled && native_available,
                },
                NotificationChannelInfo {
                    id: "remote".into(),
                    label: "远程消息推送".into(),
                    available: false,
                    enabled: false,
                },
            ],
            recent: self.recent.iter().cloned().collect(),
            error: self.native_status.error.clone(),
        }
    }
}

/// 托管在 Tauri App 中的通知中心状态。
#[derive(Default)]
pub struct NotificationHub {
    engine: Mutex<NotificationEngine>,
}

/// 将核心层产出的额度告警 `HudEvent` 翻译为通知中心请求；非额度事件或规则关闭推送返回 `None`。
pub fn quota_event_to_request(
    event: &HudEvent,
    preferences: &DesktopPreferences,
    account_key: Option<&str>,
) -> Option<NotificationRequest> {
    let (prefix, severity) = match event.kind {
        HudEventKind::QuotaExhausted => ("额度已耗尽", NotificationSeverity::Critical),
        HudEventKind::QuotaLow => ("额度偏低", NotificationSeverity::Warning),
        HudEventKind::TurnCompleted => return None,
    };

    let rule = preferences
        .display_rules
        .iter()
        .find(|rule| rule.vendor == event.vendor && rule.account_key.as_deref() == account_key);
    let rule_push = rule
        .map(|item| item.message_push)
        .unwrap_or(preferences.message_push_enabled);
    if !rule_push {
        return None;
    }

    let cooldown = rule
        .and_then(|item| item.message_push_interval_minutes)
        .unwrap_or(preferences.message_push_interval_minutes);
    let vendor_label = vendor_display_name(&event.vendor);
    let kind_key = match event.kind {
        HudEventKind::QuotaExhausted => "exhausted",
        HudEventKind::QuotaLow => "low",
        HudEventKind::TurnCompleted => "turn",
    };

    Some(NotificationRequest {
        title: format!("{vendor_label} {prefix} · {}", event.title),
        body: event.body.clone().unwrap_or_default(),
        severity,
        dedupe_key: Some(format!(
            "quota:{}",
            quotanest_collector::outlets::lan::hash_usage_token(&format!(
                "{:?}",
                (&event.vendor, &event.title, kind_key, account_key)
            ))
        )),
        cooldown_minutes: Some(cooldown),
    })
}

fn vendor_display_name(vendor: &str) -> String {
    match vendor {
        "codex" => "Codex".into(),
        "claude" => "Claude".into(),
        "antigravity" => "Antigravity".into(),
        "gemini-app" => "Gemini App".into(),
        "google-ai-ultra" => "Google AI Ultra (第三方)".into(),
        other => other.to_string(),
    }
}

/// 刷新并获取宿主通知状态；`request_access` 为 true 时仅允许宿主设置页触发系统授权。
pub async fn status(app: &AppHandle, request_access: bool) -> NotificationStatus {
    let native = crate::platform::native_notification_status(request_access).await;
    let prefs = crate::preferences::snapshot(app).preferences;
    let hub = app.state::<NotificationHub>();
    let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
    engine.update_native_status(native);
    let snapshot = engine.build_status(&prefs);
    drop(engine);
    if request_access {
        let _ = app.emit(EVENT_NOTIFICATIONS_STATUS, &snapshot);
    }
    snapshot
}

/// 广播最新通知状态（不重新请求系统权限，复用缓存的平台授权快照）。
pub fn broadcast_status(app: &AppHandle) {
    let Some(hub) = app.try_state::<NotificationHub>() else {
        return;
    };
    let prefs = crate::preferences::snapshot(app).preferences;
    let snapshot = {
        let engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.build_status(&prefs)
    };
    let _ = app.emit(EVENT_NOTIFICATIONS_STATUS, &snapshot);
}

/// 统一派发入口：供插件 `notifications.send`、后台 `host-notify` 与额度告警共用。
pub async fn dispatch(
    app: &AppHandle,
    source: &str,
    request: NotificationRequest,
) -> Result<NotificationDispatchResult, String> {
    validate_request(&request)?;
    let prefs = crate::preferences::snapshot(app).preferences;
    let hub = app.state::<NotificationHub>();
    let now = Instant::now();
    let (decision, record_id) = {
        let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
        let decision = engine.evaluate(source, &request, &prefs, now);
        let id = engine.next_id(source);
        (decision, id)
    };

    match decision {
        DispatchDecision::Suppress(reason) => {
            let record = NotificationRecord {
                id: record_id,
                source: source.to_string(),
                title: request.title.trim().to_string(),
                body: request.body.trim().to_string(),
                severity: request.severity,
                delivered: false,
                reason: Some(reason.clone()),
                created_at: Utc::now().to_rfc3339(),
            };
            {
                let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
                engine.push_record(record);
            }
            broadcast_status(app);
            Ok(NotificationDispatchResult {
                delivered: false,
                suppressed: true,
                reason: Some(reason),
            })
        }
        DispatchDecision::Deliver { dedupe_key, .. } => {
            let title = request.title.trim().to_string();
            let body = request.body.trim().to_string();
            let critical = request.severity == NotificationSeverity::Critical;
            let send_result =
                crate::platform::native_notification_send(&title, &body, &record_id, critical)
                    .await;
            let native_after = crate::platform::native_notification_status(false).await;
            let (delivered, reason) = match send_result {
                Ok(()) => (true, None),
                Err(error) => (false, Some(error)),
            };
            let record = NotificationRecord {
                id: record_id,
                source: source.to_string(),
                title,
                body,
                severity: request.severity,
                delivered,
                reason: reason.clone(),
                created_at: Utc::now().to_rfc3339(),
            };
            {
                let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
                engine.update_native_status(native_after);
                if delivered {
                    engine.mark_delivered(source, dedupe_key.as_deref(), request.severity, now);
                }
                engine.push_record(record);
            }
            broadcast_status(app);
            Ok(NotificationDispatchResult {
                delivered,
                suppressed: false,
                reason,
            })
        }
    }
}

/// 宿主设置页「发送测试通知」：跳过总开关与冷却限制，直接验证系统通知权限与横幅展示。
pub async fn send_test(app: &AppHandle) -> Result<NotificationDispatchResult, String> {
    let title = "QuotaNest 测试通知";
    let body = "本机系统通知已连通，后续各功能插件的预警将通过此通道提醒您。";
    let hub = app.state::<NotificationHub>();
    let record_id = {
        let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.next_id("host-test")
    };
    let send_result =
        crate::platform::native_notification_send(title, body, &record_id, false).await;
    let native_after = crate::platform::native_notification_status(false).await;
    let (delivered, reason) = match send_result {
        Ok(()) => (true, None),
        Err(error) => (false, Some(error)),
    };
    let record = NotificationRecord {
        id: record_id,
        source: "host".into(),
        title: title.into(),
        body: body.into(),
        severity: NotificationSeverity::Info,
        delivered,
        reason: reason.clone(),
        created_at: Utc::now().to_rfc3339(),
    };
    {
        let mut engine = hub.engine.lock().unwrap_or_else(|e| e.into_inner());
        engine.update_native_status(native_after);
        engine.push_record(record);
    }
    broadcast_status(app);
    Ok(NotificationDispatchResult {
        delivered,
        suppressed: false,
        reason,
    })
}

/// 由 `TauriOutlet::emit` 异步调用：在 `usage` 插件启用且规则开启推送时送出额度预警通知。
pub async fn handle_hud_event(app: AppHandle, event: HudEvent, account_key: Option<String>) {
    if !crate::plugins::is_enabled(&app, "usage") {
        return;
    }
    let prefs = crate::preferences::snapshot(&app).preferences;
    let Some(request) = quota_event_to_request(&event, &prefs, account_key.as_deref()) else {
        return;
    };
    let _ = dispatch(&app, "usage", request).await;
}

#[tauri::command]
pub async fn notification_status(
    app: AppHandle,
    request_access: Option<bool>,
) -> Result<NotificationStatus, String> {
    Ok(status(&app, request_access.unwrap_or(false)).await)
}

#[tauri::command]
pub async fn send_test_notification(app: AppHandle) -> Result<NotificationDispatchResult, String> {
    send_test(&app).await
}

#[tauri::command]
pub async fn set_notification_preferences(
    app: AppHandle,
    options: NotificationPreferences,
) -> Result<DesktopSettings, String> {
    let normalized = normalize_preferences(options)?;
    let settings = crate::preferences::save(&app, |next| next.notifications = normalized)?;
    broadcast_status(&app);
    Ok(settings)
}
