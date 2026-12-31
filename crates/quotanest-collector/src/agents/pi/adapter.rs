//! Pi 适配器：本机探测与 `~/.pi/agent/sessions` 增量活动采集。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Platform, PortResult, QuotaCapability,
};

use super::activity::PiActivity;
use crate::recipes::locate_executable;

/// 覆盖 Pi 数据目录的环境变量。
pub const PI_AGENT_DIR_ENV: &str = "PI_CODING_AGENT_DIR";

/// `Installation::details` 键：会话目录。
pub const PI_SESSIONS_KEY: &str = "sessions";

/// Pi 适配器。无套餐额度接口，专注本机 Token 与会话采集。
pub struct PiAdapter {
    info: AgentInfo,
}

impl Default for PiAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl PiAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("pi", "Pi"),
        }
    }

    fn agent_dir(platform: &Arc<dyn Platform>) -> String {
        if let Some(configured) = platform.environment().get(PI_AGENT_DIR_ENV)
            && !configured.is_empty()
        {
            return configured.clone();
        }
        platform
            .paths()
            .join(&[platform.paths().home(), ".pi", "agent"])
    }
}

#[async_trait]
impl AgentAdapter for PiAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let agent_dir = Self::agent_dir(platform);
        let sessions_dir = paths.join(&[&agent_dir, "sessions"]);
        let sessions_exists = platform.fs().exists(&sessions_dir).await;

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "pi"]),
            "/opt/homebrew/bin/pi".to_string(),
            "/usr/local/bin/pi".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["pi"], &refs).await;

        if executable.is_none() && !sessions_exists {
            return Ok(None);
        }

        let data_directories = if sessions_exists {
            vec![sessions_dir.clone()]
        } else {
            Vec::new()
        };
        let details = BTreeMap::from([(PI_SESSIONS_KEY.to_string(), sessions_dir)]);

        Ok(Some(Installation {
            executable,
            data_directories,
            version: None,
            details,
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let sessions = installation
            .data_directories
            .first()
            .cloned()
            .or_else(|| installation.details.get(PI_SESSIONS_KEY).cloned())?;
        Some(Arc::new(PiActivity::new(platform.clone(), sessions)))
    }
}
