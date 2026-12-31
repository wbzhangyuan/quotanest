//! GitHub Copilot 适配器：探测 Copilot CLI / 配置与 `gh` 登录态，自动启用额度与活动采集。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::activity::CopilotActivity;
use super::quota::CopilotQuota;
use crate::recipes::locate_executable;

pub const COPILOT_HOME_ENV: &str = "COPILOT_HOME";
pub const COPILOT_GH_KEY: &str = "ghExecutable";
pub const COPILOT_SESSIONS_KEY: &str = "sessions";

pub struct CopilotAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl CopilotAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("copilot", "GitHub Copilot"),
            clock,
        }
    }

    fn copilot_home(platform: &Arc<dyn Platform>) -> String {
        if let Some(configured) = platform.environment().get(COPILOT_HOME_ENV)
            && !configured.is_empty()
        {
            return configured.clone();
        }
        platform
            .paths()
            .join(&[platform.paths().home(), ".copilot"])
    }
}

#[async_trait]
impl AgentAdapter for CopilotAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let home = Self::copilot_home(platform);
        let sessions = paths.join(&[&home, "session-state"]);
        let config_file = paths.join(&[&home, "config.json"]);

        let sessions_exists = platform.fs().exists(&sessions).await;
        let config_exists = platform.fs().exists(&config_file).await;

        let explicit_copilot = [
            paths.join(&[paths.home(), ".local", "bin", "copilot"]),
            "/opt/homebrew/bin/copilot".to_string(),
            "/usr/local/bin/copilot".to_string(),
        ];
        let copilot_refs: Vec<&str> = explicit_copilot.iter().map(String::as_str).collect();
        let copilot_bin = locate_executable(platform.as_ref(), &["copilot"], &copilot_refs).await;

        let explicit_gh = [
            "/opt/homebrew/bin/gh".to_string(),
            "/usr/local/bin/gh".to_string(),
            "/usr/bin/gh".to_string(),
        ];
        let gh_refs: Vec<&str> = explicit_gh.iter().map(String::as_str).collect();
        let gh_bin = locate_executable(platform.as_ref(), &["gh"], &gh_refs).await;

        if copilot_bin.is_none() && !sessions_exists && !(config_exists && gh_bin.is_some()) {
            return Ok(None);
        }

        let mut details = BTreeMap::from([(COPILOT_SESSIONS_KEY.to_string(), sessions.clone())]);
        if let Some(gh) = gh_bin {
            details.insert(COPILOT_GH_KEY.to_string(), gh);
        }
        let data_directories = if sessions_exists {
            vec![sessions]
        } else {
            Vec::new()
        };

        Ok(Some(Installation {
            executable: copilot_bin,
            data_directories,
            version: None,
            details,
        }))
    }

    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let gh = installation.details.get(COPILOT_GH_KEY)?;
        Some(Arc::new(CopilotQuota::new(
            platform.clone(),
            gh,
            Arc::clone(&self.clock),
        )))
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let sessions = installation.data_directories.first()?;
        Some(Arc::new(CopilotActivity::new(platform.clone(), sessions)))
    }
}
