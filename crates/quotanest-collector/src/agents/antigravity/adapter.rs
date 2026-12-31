//! Antigravity (agy) 的 [`AgentAdapter`]：本机探测、额度读取与多端活动采集。
//!
//! 活动读取桌面端 `~/.gemini/antigravity/brain`、CLI 端 `~/.gemini/antigravity-cli/brain`
//! 及 Orca 托管会话目录 `orca/agy-sessions/<session>/brain` 下的 `transcript.jsonl`；
//! 额度调用本机官方 `agy` CLI 的 `/usage` 无头 JSON 接口。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::activity::AntigravityActivity;
use super::quota::AntigravityQuota;
use crate::recipes::locate_executable;

/// 改写数据目录的环境变量；非空才算数。
pub const ANTIGRAVITY_HOME_ENV: &str = "ANTIGRAVITY_HOME";

/// [`Installation::details`] 的键：Antigravity 数据目录。
pub const ANTIGRAVITY_HOME_KEY: &str = "antigravityHome";

/// [`Installation::details`] 的键：主转录根目录（`<ANTIGRAVITY_HOME>/brain`）。
pub const ANTIGRAVITY_BRAIN_KEY: &str = "brain";

/// [`Installation::details`] 的键：CLI 转录根目录（`~/.gemini/antigravity-cli/brain`）。
pub const ANTIGRAVITY_CLI_BRAIN_KEY: &str = "cliBrain";

/// [`Installation::details`] 的键：Orca 托管的 `agy-sessions` 根目录列表（换行分隔）。
pub const ANTIGRAVITY_ORCA_SESSIONS_KEY: &str = "orcaSessions";

/// [`Installation::details`] 的键：探测时是否存在任一活动目录（`"true"` / `"false"`）。
pub const ANTIGRAVITY_BRAINS_EXISTS_KEY: &str = "brainsExists";

/// CLI 可执行文件名。
const EXECUTABLE_NAME: &str = "agy";

/// 存放会话目录的子目录名。
const BRAIN_DIRECTORY: &str = "brain";

/// Orca 托管 Antigravity 会话的目录名。
const ORCA_AGY_SESSIONS_DIRECTORY: &str = "agy-sessions";

/// 判断路径末段是否为 `agy-sessions`（同时兼容 `/` 与 `\`）。
fn is_orca_sessions_root(path: &str) -> bool {
    path.replace('\\', "/")
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        == Some(ORCA_AGY_SESSIONS_DIRECTORY)
}

/// Antigravity (agy) 适配器。无内部 IO 状态。
pub struct AntigravityAdapter {
    info: AgentInfo,
    /// 额度读数的观测时间来源。
    clock: Arc<dyn Clock>,
}

impl AntigravityAdapter {
    /// 厂商 id 与展示名固定为 `"antigravity"` / `"Antigravity"`；观测时间来源由调用方注入。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("antigravity", "Antigravity"),
            clock,
        }
    }

    /// 主数据目录：`ANTIGRAVITY_HOME` 非空时优先，否则 `~/.gemini/antigravity`。
    fn antigravity_home_of(platform: &Arc<dyn Platform>) -> (String, bool) {
        if let Some(configured) = platform.environment().get(ANTIGRAVITY_HOME_ENV)
            && !configured.is_empty()
        {
            return (configured.clone(), true);
        }
        (
            platform
                .paths()
                .join(&[platform.paths().home(), ".gemini", "antigravity"]),
            false,
        )
    }

    /// Orca 托管 `agy` 会话的根目录候选（跨平台，不做 `cfg` 判断）。
    fn orca_sessions_candidates(platform: &Arc<dyn Platform>) -> Vec<String> {
        let paths = platform.paths();
        let mut candidates = vec![paths.join(&[
            paths.home(),
            "Library",
            "Application Support",
            "orca",
            ORCA_AGY_SESSIONS_DIRECTORY,
        ])];
        if let Some(xdg) = platform.environment().get("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            candidates.push(paths.join(&[xdg, "orca", ORCA_AGY_SESSIONS_DIRECTORY]));
        }
        candidates.push(paths.join(&[
            paths.home(),
            ".config",
            "orca",
            ORCA_AGY_SESSIONS_DIRECTORY,
        ]));
        if let Some(appdata) = platform.environment().get("APPDATA")
            && !appdata.is_empty()
        {
            candidates.push(paths.join(&[appdata, "orca", ORCA_AGY_SESSIONS_DIRECTORY]));
        }
        let mut unique = Vec::new();
        for dir in candidates {
            if !unique.contains(&dir) {
                unique.push(dir);
            }
        }
        unique
    }

    /// 桌面端应用存储候选路径（用于可选读取登录邮箱，不做平台 `cfg` 判断）。
    fn app_storage_candidates(platform: &Arc<dyn Platform>) -> Vec<String> {
        let paths = platform.paths();
        vec![
            paths.join(&[
                paths.home(),
                "Library",
                "Application Support",
                "Antigravity",
                "app_storage.json",
            ]),
            paths.join(&[paths.home(), ".config", "Antigravity", "app_storage.json"]),
        ]
    }

    /// `agy` 可执行文件显式候选路径，之后再回退到平台 `PATH`。
    fn explicit_candidates(platform: &Arc<dyn Platform>) -> Vec<String> {
        let paths = platform.paths();
        vec![
            paths.join(&[paths.home(), ".local", "bin", EXECUTABLE_NAME]),
            paths.join(&[
                paths.home(),
                ".gemini",
                "antigravity",
                "bin",
                EXECUTABLE_NAME,
            ]),
            "/opt/homebrew/bin/agy".to_string(),
            "/usr/local/bin/agy".to_string(),
        ]
    }
}

#[async_trait]
impl AgentAdapter for AntigravityAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let (home, overridden) = Self::antigravity_home_of(platform);
        let brain = paths.join(&[home.as_str(), BRAIN_DIRECTORY]);
        let cli_brain = (!overridden)
            .then(|| paths.join(&[paths.home(), ".gemini", "antigravity-cli", BRAIN_DIRECTORY]));

        let mut data_directories = Vec::new();
        if platform.fs().exists(&brain).await {
            data_directories.push(brain.clone());
        }
        if let Some(cli) = cli_brain.as_ref()
            && platform.fs().exists(cli).await
        {
            data_directories.push(cli.clone());
        }

        let mut existing_orca_sessions = Vec::new();
        if !overridden {
            for candidate in Self::orca_sessions_candidates(platform) {
                if platform.fs().exists(&candidate).await {
                    existing_orca_sessions.push(candidate.clone());
                    data_directories.push(candidate);
                }
            }
        }

        let candidates = Self::explicit_candidates(platform);
        let candidate_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
        let executable =
            locate_executable(platform.as_ref(), &[EXECUTABLE_NAME], &candidate_refs).await;

        let brains_exists = !data_directories.is_empty();
        if executable.is_none() && !brains_exists {
            return Ok(None);
        }

        let mut details = BTreeMap::from([
            (ANTIGRAVITY_HOME_KEY.to_string(), home),
            (ANTIGRAVITY_BRAIN_KEY.to_string(), brain),
            (
                ANTIGRAVITY_BRAINS_EXISTS_KEY.to_string(),
                brains_exists.to_string(),
            ),
        ]);
        if let Some(cli) = cli_brain {
            details.insert(ANTIGRAVITY_CLI_BRAIN_KEY.to_string(), cli);
        }
        if !existing_orca_sessions.is_empty() {
            details.insert(
                ANTIGRAVITY_ORCA_SESSIONS_KEY.to_string(),
                existing_orca_sessions.join("\n"),
            );
        }

        Ok(Some(Installation {
            executable,
            data_directories,
            version: None,
            details,
        }))
    }

    /// 存在本机 `agy` CLI 可执行文件时启用官方 `/usage` 额度读取。
    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let executable = installation.executable.as_deref()?;
        Some(Arc::new(
            AntigravityQuota::new(platform.clone(), executable, Arc::clone(&self.clock))
                .with_app_storage_candidates(Self::app_storage_candidates(platform)),
        ))
    }

    /// 存在任一活动目录时启用增量采集；手搓空 `Installation` 时回退到默认 `brain` 目录。
    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation
            .details
            .get(ANTIGRAVITY_BRAINS_EXISTS_KEY)
            .is_some_and(|exists| exists == "false")
        {
            return None;
        }
        let marked_sessions: BTreeSet<&str> = installation
            .details
            .get(ANTIGRAVITY_ORCA_SESSIONS_KEY)
            .map(|value| value.lines().filter(|line| !line.is_empty()).collect())
            .unwrap_or_default();

        let mut brain_roots = Vec::new();
        let mut session_roots = Vec::new();
        if !installation.data_directories.is_empty() {
            for dir in &installation.data_directories {
                if marked_sessions.contains(dir.as_str()) || is_orca_sessions_root(dir) {
                    session_roots.push(dir.clone());
                } else {
                    brain_roots.push(dir.clone());
                }
            }
        } else if let Some(brain) = installation.details.get(ANTIGRAVITY_BRAIN_KEY) {
            brain_roots.push(brain.clone());
        } else {
            let (home, _) = Self::antigravity_home_of(platform);
            brain_roots.push(platform.paths().join(&[home.as_str(), BRAIN_DIRECTORY]));
        }

        Some(Arc::new(AntigravityActivity::new_with_sessions(
            platform.clone(),
            brain_roots,
            session_roots,
        )))
    }
}
