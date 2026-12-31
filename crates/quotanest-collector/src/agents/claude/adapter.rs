//! Claude Code 的 [`AgentAdapter`]：在本机找到它，并把额度、活动两项能力接出来。
//!
//! adapter 只翻译不判断：回合状态、额度归一化与告警都在 core 里做一次。
//! 这里也不在 [`ClaudeAdapter::detect`] 与各项能力之间保存 IO 状态——探测到的事实
//! 全写进 [`Installation`]，能力从它的 `details` 里取。
//!
//! 两点：`AgentAdapter::info()` 返回借用，所以 [`AgentInfo`] 是字段而不是每次现造；
//! 观测时间来源也是字段，**必须由调用方给**——没有缺省值，缺省值正是
//! 「时间源散在各处」的来路。
//!
//! [`ClaudeAdapter::detect`] 从不失败，永远返回 `Ok`：端口留着 `Err` 是给别家用的。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::activity::ClaudeActivity;
use super::quota::ClaudeQuota;
use crate::agents::json::basename;
use crate::recipes::{locate_executable, newest_first};

/// 改写配置目录的环境变量；非空才算数。
pub const CLAUDE_CONFIG_DIR_ENV: &str = "CLAUDE_CONFIG_DIR";

/// [`Installation::details`] 的键：配置目录。
pub const CLAUDE_CONFIG_DIR_KEY: &str = "configDir";

/// [`Installation::details`] 的键：账号档案（`.claude.json`）的路径。
pub const CLAUDE_PROFILE_KEY: &str = "profile";

/// [`Installation::details`] 的键：转录根目录（`<配置目录>/projects`）。
pub const CLAUDE_PROJECTS_KEY: &str = "projects";

/// [`Installation::details`] 的键：探测时 projects 目录存不存在（`"true"` / `"false"`）。
///
/// 能力方法是同步的、不能自己做 IO，所以「有没有转录可读」这个事实只能由
/// [`ClaudeAdapter::detect`] 记下来，[`ClaudeAdapter::activity`] 照着它返回 `None`。
/// 键缺席（别处手搓的 [`Installation`]）按存在处理，只有明确的 `"false"` 才拒绝。
pub const CLAUDE_PROJECTS_EXISTS_KEY: &str = "projectsExists";

/// Claude Code。
pub struct ClaudeAdapter {
    info: AgentInfo,
    /// 额度读数的观测时间来源。
    clock: Arc<dyn Clock>,
}

impl ClaudeAdapter {
    /// id 与展示名写死；观测时间来源由调用方给，
    /// 与 [`super::super::codex::adapter::CodexAdapter`] 对称。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("claude", "Claude Code"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for ClaudeAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    /// 配置目录 = `CLAUDE_CONFIG_DIR`（非空）否则 `~/.claude`；账号档案在设了
    /// 环境变量时跟着配置目录走，否则是 `~/.claude.json`。
    ///
    /// 可执行文件先试显式候选（npm / 官方安装脚本 / Homebrew / 版本目录里最新的
    /// 那个），再退回平台的搜索路径。可执行文件与 projects 目录都不存在才算没装：
    /// 只有转录没有二进制时活动照读，只有二进制没有转录时额度照取。
    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let configured = platform
            .environment()
            .get(CLAUDE_CONFIG_DIR_ENV)
            .filter(|value| !value.is_empty());

        let config_directory = match configured {
            Some(directory) => directory.clone(),
            None => paths.join(&[paths.home(), ".claude"]),
        };
        let profile = match configured {
            Some(_) => paths.join(&[&config_directory, ".claude.json"]),
            None => paths.join(&[paths.home(), ".claude.json"]),
        };
        let projects = paths.join(&[&config_directory, "projects"]);

        // 版本目录里的每一项都是候选，新的在前；目录不存在时是空列表。
        // 跳过以 `.` 开头的杂项（`.DS_Store` 之类），它们不是二进制却会被当成最新版本。
        let versions_directory =
            paths.join(&[paths.home(), ".local", "share", "claude", "versions"]);
        let versions: Vec<String> = newest_first(platform.fs(), &versions_directory)
            .await
            .into_iter()
            .filter(|path| !basename(path).starts_with('.'))
            .collect();

        let mut candidates = vec![
            paths.join(&[paths.home(), ".local", "bin", "claude"]),
            paths.join(&[paths.home(), ".claude", "local", "claude"]),
            "/opt/homebrew/bin/claude".to_string(),
            "/usr/local/bin/claude".to_string(),
        ];
        candidates.extend(versions.iter().cloned());
        let candidates: Vec<&str> = candidates.iter().map(String::as_str).collect();

        let executable = locate_executable(platform.as_ref(), &["claude"], &candidates).await;

        let projects_exists = platform.fs().exists(&projects).await;
        if executable.is_none() && !projects_exists {
            return Ok(None);
        }

        Ok(Some(Installation {
            // 版本号只在可执行文件就是版本目录里的某一项时才知道；本步不为了版本号拉进程。
            version: executable
                .as_ref()
                .filter(|path| versions.contains(path))
                .map(|path| basename(path).to_string()),
            executable,
            data_directories: vec![projects.clone()],
            details: BTreeMap::from([
                (CLAUDE_CONFIG_DIR_KEY.to_string(), config_directory),
                (CLAUDE_PROFILE_KEY.to_string(), profile),
                (CLAUDE_PROJECTS_KEY.to_string(), projects),
                (
                    CLAUDE_PROJECTS_EXISTS_KEY.to_string(),
                    projects_exists.to_string(),
                ),
            ]),
        }))
    }

    /// 没有可执行文件就问不了额度（只有转录的机器）。
    ///
    /// 观测时间取构造时收下的时钟，两家 adapter 同一个来源。
    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let executable = installation.executable.as_deref()?;
        let mut quota = ClaudeQuota::new(platform.clone(), executable, self.clock.clone());
        if let Some(directory) = installation.details.get(CLAUDE_CONFIG_DIR_KEY) {
            quota = quota.with_working_directory(directory.clone());
        }
        if let Some(profile) = installation.details.get(CLAUDE_PROFILE_KEY) {
            quota = quota.with_profile_path(profile.clone());
        }
        Some(Arc::new(quota))
    }

    /// projects 目录不存在就没有转录可读；键缺席按存在处理。
    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation
            .details
            .get(CLAUDE_PROJECTS_EXISTS_KEY)
            .is_some_and(|exists| exists == "false")
        {
            return None;
        }
        let projects = installation.details.get(CLAUDE_PROJECTS_KEY)?;
        Some(Arc::new(ClaudeActivity::new(
            platform.clone(),
            projects.clone(),
        )))
    }
}
