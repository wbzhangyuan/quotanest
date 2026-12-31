//! 设置页的本地只读检测。复用采集器探测路径，禁止将绝对路径、账号与原始错误传给前端。
use std::{
    fs, io,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use quotanest_collector::agents::{
    all_adapters,
    codex::{CodexAdapter, accepts_rollout},
};
use quotanest_collector::platform::{HostPlatform, SystemClock};
use quotanest_core::{
    domain::compact_summary::{STALE_AFTER_SECONDS, current_account_quotas},
    ports::Platform,
};
use quotanest_protocol::models::UsageReport;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use ts_rs::TS;

use crate::{platform::executable_file, plugins::plugin_list, preferences, state::DesktopState};

#[derive(Default)]
pub(crate) struct Startup {
    pub failure: OnceLock<&'static str>,
}

#[derive(Debug, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum CheckState {
    Ready,
    Attention,
    Blocked,
    Optional,
    Pending,
    Disabled,
}
use CheckState::*;

#[derive(Debug, Serialize, TS)]
pub struct Check {
    pub group: String,
    pub label: String,
    pub state: CheckState,
    pub detail: String,
}

impl Check {
    fn new(group: &str, label: &str, state: CheckState, detail: impl Into<String>) -> Self {
        Self {
            group: group.into(),
            label: label.into(),
            state,
            detail: detail.into(),
        }
    }
}

pub fn command_check(group: &str, path: Option<&str>, enabled: bool) -> Check {
    let (status, text) = match path {
        None if !enabled => (Disabled, "获取套餐余额已关闭，无需命令。"),
        None => (
            Attention,
            "未找到命令。可继续统计本机日志，查询额度需安装对应客户端。",
        ),
        Some(p) if !executable_file(p) => (Attention, "命令不可执行，请检查客户端安装及执行权限。"),
        Some(p) if p.contains("/ChatGPT.app/") => (Ready, "已找到 ChatGPT.app 内置的 Codex 命令。"),
        Some(p) if p.contains("/Codex.app/") => (Ready, "已找到 Codex.app 内置命令。"),
        Some(_) => (Ready, "已找到独立命令。"),
    };
    Check::new(group, "命令入口", status, text)
}

/// 定向抽查 Antigravity 的 `brain` 与 Orca `agy-sessions` 根目录，避免遍历 `builtin/`、`chunks/` 等数万无关文件。
fn antigravity_log_check(group: &str, roots: Vec<String>, installed: bool) -> Check {
    let row = |s, t: &str| Check::new(group, "Token 日志", s, t);
    let mut readable = false;
    let mut failed = false;

    let check_brain = |brain: &PathBuf, readable: &mut bool, failed: &mut bool| -> bool {
        let entries = match fs::read_dir(brain) {
            Ok(entries) => {
                *readable = true;
                entries
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => {
                *failed = true;
                return false;
            }
        };
        for item in entries {
            let Ok(item) = item else {
                *failed = true;
                continue;
            };
            let Ok(kind) = item.file_type() else {
                *failed = true;
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let transcript = item
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            match fs::File::open(&transcript).and_then(|f| f.metadata()) {
                Ok(meta) if meta.len() > 0 => return true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(_) => *failed = true,
                _ => {}
            }
        }
        false
    };

    for root in roots.into_iter().map(PathBuf::from) {
        if root.file_name().and_then(|n| n.to_str()) == Some("agy-sessions") {
            let entries = match fs::read_dir(&root) {
                Ok(entries) => {
                    readable = true;
                    entries
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => {
                    failed = true;
                    continue;
                }
            };
            for item in entries {
                let Ok(item) = item else {
                    failed = true;
                    continue;
                };
                let Ok(kind) = item.file_type() else {
                    failed = true;
                    continue;
                };
                if !kind.is_dir() {
                    continue;
                }
                if check_brain(&item.path().join("brain"), &mut readable, &mut failed) {
                    return row(Ready, "已抽查到可读取的非空会话日志。");
                }
            }
        } else if check_brain(&root, &mut readable, &mut failed) {
            return row(Ready, "已抽查到可读取的非空会话日志。");
        }
    }

    if failed {
        row(
            Attention,
            "无法读取日志，请检查当前用户对会话目录和文件的读取权限。",
        )
    } else if readable {
        row(
            Pending,
            "目录可读，暂未发现非空日志。完成一次本机会话后重新检测。",
        )
    } else if !installed {
        Check::new(
            group,
            "客户端",
            Optional,
            "未检测到此来源。未使用时无需安装。",
        )
    } else {
        row(
            Attention,
            "未找到会话目录。请确认使用同一系统用户，并检查客户端数据目录。",
        )
    }
}

/// 仅读目录项和文件元数据，尝试打开一份非空日志，不读取内容，也不跟随后代软链接。
pub fn log_check(group: &str, vendor: &str, roots: Vec<String>, installed: bool) -> Check {
    if vendor == "antigravity" {
        return antigravity_log_check(group, roots, installed);
    }
    let mut pending: Vec<_> = roots.into_iter().map(PathBuf::from).collect();
    let mut readable = false;
    let mut failed = false;
    let mut visited = 0;
    let row = |s, t: &str| Check::new(group, "Token 日志", s, t);
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => {
                readable = true;
                entries
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => {
                failed = true;
                continue;
            }
        };
        for item in entries {
            visited += 1;
            if visited > 12000 {
                return row(Pending, "目录较大，抽查范围内暂未找到日志。");
            }
            let Ok(item) = item else {
                failed = true;
                continue;
            };
            let Ok(kind) = item.file_type() else {
                failed = true;
                continue;
            };
            let path = item.path();
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            if !kind.is_file() {
                continue;
            }
            let name = path.to_string_lossy();
            let accepted = match vendor {
                "codex" => accepts_rollout(&name),
                "opencode" => name.ends_with(".db") || name.ends_with(".json"),
                "gemini" | "cline" | "roo" | "amp" => name.ends_with(".json"),
                "qwen" => name.ends_with(".json") || name.ends_with(".jsonl"),
                "goose" => name.ends_with(".db") || name.ends_with(".jsonl"),
                "cursor" => name.ends_with(".vscdb"),
                "kiro" => name.ends_with(".sqlite3") || name.ends_with(".jsonl"),
                _ => name.ends_with(".jsonl"),
            };
            if !accepted {
                continue;
            }
            match fs::File::open(path).and_then(|f| f.metadata()) {
                Ok(meta) if meta.len() > 0 => return row(Ready, "已抽查到可读取的非空会话日志。"),
                Err(_) => failed = true,
                _ => {}
            }
        }
    }
    if failed {
        row(
            Attention,
            "无法读取日志，请检查当前用户对会话目录和文件的读取权限。",
        )
    } else if readable {
        row(
            Pending,
            "目录可读，暂未发现非空日志。完成一次本机会话后重新检测。",
        )
    } else if !installed {
        let help = if vendor == "codex" {
            "未发现命令或会话目录。使用 Codex 时请确认桌面应用已安装在应用程序目录，并检查 CODEX_HOME。"
        } else {
            "未检测到此来源。未使用时无需安装。"
        };
        Check::new(group, "客户端", Optional, help)
    } else {
        row(
            Attention,
            "未找到会话目录。请确认使用同一系统用户，并检查客户端数据目录。",
        )
    }
}

pub fn quota_check(
    group: &str,
    vendor: &str,
    report: Option<&UsageReport>,
    enabled: bool,
) -> Check {
    let row = |s, t: &str| Check::new(group, "套餐额度", s, t);
    if !enabled {
        return row(Disabled, "已关闭获取套餐余额，不影响本机 Token 统计。");
    }
    let Some(report) = report else {
        return row(Pending, "尚未收到采集报告，请稍后重新检测。");
    };
    if let Some(notice) = report.notices.get(vendor) {
        let tip = match notice.split('（').next().unwrap_or_default() {
            "未登录" => "请先在对应客户端登录，再刷新额度。",
            "当前套餐没有额度信息" => "当前套餐不提供额度信息。",
            "额度读取超时" => "上次读取超时，请检查网络连接后刷新。",
            "未安装客户端" => "上次采集未识别客户端，请检查安装位置后刷新。",
            _ if notice.contains("error sending request") => {
                "上次额度请求未能发出，请检查网络连接或代理设置后在主界面刷新。"
            }
            _ => "上次读取失败，请检查客户端登录状态和网络后刷新。",
        };
        return row(Attention, tip);
    }
    let windows = current_account_quotas(report, vendor);
    if windows.is_empty() {
        return row(
            Pending,
            "尚无当前账号的额度读数，请等待采集或在主界面刷新。",
        );
    }
    let now = chrono::Utc::now();
    if windows.iter().any(|q| {
        now.signed_duration_since(q.observed_at).num_seconds() > STALE_AFTER_SECONDS as i64
    }) {
        return row(Attention, "上次额度读数已过期，请在主界面刷新。");
    }
    let seconds = windows
        .iter()
        .map(|q| {
            now.signed_duration_since(q.observed_at)
                .num_seconds()
                .max(0)
        })
        .min()
        .unwrap_or_default();
    let when = if seconds < 60 {
        "1 分钟内".to_string()
    } else {
        format!("{} 分钟前", seconds / 60)
    };
    row(Ready, &format!("{when}已取得当前账号的额度。"))
}

async fn check_agent(
    adapter: &dyn quotanest_core::ports::AgentAdapter,
    platform: &Arc<dyn Platform>,
    report: Option<&UsageReport>,
    prefs: &crate::types::DesktopPreferences,
) -> Vec<Check> {
    let group = &adapter.info().display_name;
    let vendor = &adapter.info().id;
    if prefs.disabled_agents.iter().any(|item| item == vendor) {
        return vec![Check::new(
            group,
            "来源状态",
            Disabled,
            "已在「AI 来源」中停用采集。可在用量插件设置中随时重新启用。",
        )];
    }
    let install = match adapter.detect(platform).await {
        Ok(install) => install,
        Err(_) => {
            return vec![Check::new(
                group,
                "客户端",
                Attention,
                "探测失败，请检查安装位置和目录权限。",
            )];
        }
    };
    let executable = install.as_ref().and_then(|i| i.executable.as_deref());
    let roots = match install.as_ref() {
        Some(i) => adapter
            .activity(i, platform)
            .map(|a| a.watched_directories().to_vec())
            .unwrap_or_default(),
        None if vendor == "codex" => vec![CodexAdapter::sessions_path(platform)],
        None => Vec::new(),
    };
    let enabled = prefs.quota_fetch_enabled;
    let installed = install.is_some();
    if vendor == "gemini-app" {
        if !installed {
            return vec![Check::new(
                group,
                "浏览器桥接",
                Optional,
                "尚未收到浏览器扩展推送。如需监控 Gemini App 额度，请加载仓库内 extensions/gemini-app-bridge 扩展并登录 gemini.google.com。",
            )];
        }
        return vec![
            Check::new(
                group,
                "浏览器桥接",
                Ready,
                "已收到本机浏览器扩展推送的 Gemini App 额度快照。",
            ),
            quota_check(group, vendor, report, enabled),
        ];
    }
    if vendor == "google-ai-ultra" {
        if !installed {
            return vec![Check::new(
                group,
                "Pi OAuth 登录态",
                Optional,
                "未检测到 Pi 的 google-ai-ultra 登录态。如需监控第三方月度共享池额度，请运行 pi auth login google-ai-ultra。",
            )];
        }
        return vec![
            Check::new(
                group,
                "Pi OAuth 登录态",
                Ready,
                "已检测到本机 Pi 的 google-ai-ultra 登录态（独立月度共享池，不影响 Antigravity / Gemini App）。",
            ),
            quota_check(group, vendor, report, enabled),
        ];
    }
    let group_name = group.clone();
    let vendor_id = vendor.clone();
    let logs =
        tokio::task::spawn_blocking(move || log_check(&group_name, &vendor_id, roots, installed))
            .await
            .unwrap_or_else(|_| Check::new(group, "Token 日志", Pending, "检查未完成，请重试。"));
    if logs.state == Optional {
        return vec![logs];
    }
    let readable = logs.state == Ready;
    let supports_quota = adapter.supports_quota();
    let mut rows = Vec::new();
    if supports_quota || executable.is_some() {
        rows.push(command_check(group, executable, enabled && supports_quota));
    }
    if install
        .as_ref()
        .is_some_and(|i| adapter.activity(i, platform).is_some())
        || vendor == "codex"
        || vendor == "claude"
        || vendor == "antigravity"
    {
        rows.push(logs);
    }
    if readable && let Some(report) = report {
        let start = crate::time_zone::day_start(chrono::Utc::now(), prefs.time_zone.as_deref());
        let has_usage =
            quotanest_core::domain::compact_summary::today_tokens(report, vendor, start) > 0;
        let shown = match vendor.as_str() {
            "codex" => prefs.dashboard_items.codex,
            "claude" => prefs.dashboard_items.claude,
            "antigravity" => prefs.dashboard_items.antigravity,
            other => prefs
                .dashboard_items
                .vendors
                .get(other)
                .copied()
                .unwrap_or(true),
        };
        rows.push(if !shown {
            Check::new(
                group,
                "主界面显示",
                Disabled,
                "此来源已隐藏。可在设置的「主界面」中开启。",
            )
        } else if has_usage {
            Check::new(group, "今日用量", Ready, "最近报告中已有今日 Token 记录。")
        } else {
            Check::new(
                group,
                "今日用量",
                Pending,
                "最近报告尚无今日用量。请核对应用时区和本机会话，等待采集完成后刷新。",
            )
        });
    }
    let has_quota_cap = install
        .as_ref()
        .is_some_and(|i| adapter.quota(i, platform).is_some());
    if supports_quota && (has_quota_cap || executable.is_some() || !enabled) {
        rows.push(quota_check(group, vendor, report, enabled));
    }
    rows
}

#[tauri::command]
pub async fn environment_check(app: AppHandle) -> Vec<Check> {
    let mut rows = Vec::new();
    let group = "应用运行";
    let state = app.try_state::<DesktopState>();
    let started = state
        .as_ref()
        .is_some_and(|s| s.assembly.runtime().status().started);
    let failure = app.state::<Startup>().failure.get().copied();
    rows.push(if let Some(hint) = failure {
        Check::new(group, "采集服务", Blocked, hint)
    } else if started {
        Check::new(group, "采集服务", Ready, "本机采集服务已启动。")
    } else {
        Check::new(group, "采集服务", Pending, "正在启动，请稍后重新检测。")
    });
    if let Some(s) = &state {
        rows.push(
            if s.assembly.store_error().is_some() || s.assembly.corrupt_archive().is_some() {
                Check::new(
                    group,
                    "本地账本",
                    Attention,
                    "账本出现异常，请检查历史用量并保留备份。",
                )
            } else {
                Check::new(group, "本地账本", Ready, "已打开本机用量数据库。")
            },
        );
    }
    let settings = preferences::snapshot(&app);
    if settings.preferences_error.is_some() {
        rows.push(Check::new(
            group,
            "应用设置",
            Attention,
            "部分设置无法载入，请在通用设置中检查。",
        ));
    }
    let (status, msg) =
        match tokio::time::timeout(Duration::from_secs(2), plugin_list(app.clone())).await {
            Ok(Ok(list)) => match list.iter().find(|p| p.manifest.id == "usage") {
                None => (
                    Disabled,
                    "未安装，如需显示用量请在插件管理中安装「AI 额度与用量」。",
                ),
                Some(p) if !p.enabled => (Disabled, "已停用，前往插件管理启用后可显示额度和用量。"),
                Some(p) if p.error.is_some() => (Attention, "插件加载异常，请前往插件管理检查。"),
                Some(_) => (Ready, "「AI 额度与用量」已启用。"),
            },
            Ok(Err(_)) => (Attention, "插件清单无法读取，请检查插件管理。"),
            Err(_) => (Pending, "插件清单暂未就绪，请稍后重试。"),
        };
    rows.push(Check::new(group, "用量插件", status, msg));
    let report = state
        .as_ref()
        .filter(|_| started)
        .and_then(|s| s.outlet.latest_report());
    let platform: Arc<dyn Platform> = match &state {
        Some(s) => s.assembly.runtime().platform().clone(),
        None => match HostPlatform::host(None) {
            Ok(host) => Arc::new(host),
            Err(_) => return rows,
        },
    };
    for adapter in all_adapters(Arc::new(SystemClock)) {
        let task = check_agent(
            adapter.as_ref(),
            &platform,
            report.as_deref(),
            &settings.preferences,
        );
        match tokio::time::timeout(Duration::from_secs(3), task).await {
            Ok(items) => rows.extend(items),
            Err(_) => rows.push(Check::new(
                &adapter.info().display_name,
                "客户端",
                Pending,
                "检查超时，请确认数据目录可用后重试。",
            )),
        }
    }
    rows
}
