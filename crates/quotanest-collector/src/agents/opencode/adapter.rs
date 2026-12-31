//! OpenCode 适配器：本机探测、`opencode.db` / 旧 JSON 活动采集与可选额度读取。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::activity::OpenCodeActivity;
use super::quota::OpenCodeQuota;
use crate::recipes::locate_executable;

pub const OPENCODE_DATA_DIR_ENV: &str = "OPENCODE_DATA_DIR";
pub const OPENCODE_DB_KEY: &str = "dbPath";
pub const OPENCODE_LEGACY_KEY: &str = "legacyMessageDir";
pub const OPENCODE_AUTH_KEY: &str = "authFile";
pub const OPENCODE_DIR_KEY: &str = "dataDir";

pub struct OpenCodeAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl OpenCodeAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("opencode", "OpenCode"),
            clock,
        }
    }

    fn data_dir(platform: &Arc<dyn Platform>) -> String {
        if let Some(configured) = platform.environment().get(OPENCODE_DATA_DIR_ENV)
            && !configured.is_empty()
        {
            return configured.clone();
        }
        platform
            .paths()
            .join(&[platform.paths().home(), ".local", "share", "opencode"])
    }
}

#[async_trait]
impl AgentAdapter for OpenCodeAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let data_dir = Self::data_dir(platform);
        let db_path = paths.join(&[&data_dir, "opencode.db"]);
        let legacy_dir = paths.join(&[&data_dir, "storage", "message"]);
        let auth_file = paths.join(&[&data_dir, "auth.json"]);

        let db_exists = platform.fs().exists(&db_path).await;
        let legacy_exists = platform.fs().exists(&legacy_dir).await;
        let auth_exists = platform.fs().exists(&auth_file).await;
        let has_env_key = platform
            .environment()
            .get("OPENCODE_API_KEY")
            .is_some_and(|v| !v.trim().is_empty());

        let explicit = [
            paths.join(&[paths.home(), ".opencode", "bin", "opencode"]),
            paths.join(&[paths.home(), ".local", "bin", "opencode"]),
            "/opt/homebrew/bin/opencode".to_string(),
            "/usr/local/bin/opencode".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["opencode"], &refs).await;

        if executable.is_none() && !db_exists && !legacy_exists && !has_env_key {
            return Ok(None);
        }

        let mut details = BTreeMap::from([(OPENCODE_DIR_KEY.to_string(), data_dir.clone())]);
        let mut data_directories = Vec::new();
        if db_exists {
            details.insert(OPENCODE_DB_KEY.to_string(), db_path);
            data_directories.push(data_dir);
        }
        if legacy_exists {
            details.insert(OPENCODE_LEGACY_KEY.to_string(), legacy_dir.clone());
            data_directories.push(legacy_dir);
        }
        if auth_exists {
            details.insert(OPENCODE_AUTH_KEY.to_string(), auth_file);
        }

        Ok(Some(Installation {
            executable,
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
        let auth_file = installation.details.get(OPENCODE_AUTH_KEY).cloned();
        let has_env = platform
            .environment()
            .get("OPENCODE_API_KEY")
            .is_some_and(|v| !v.trim().is_empty());
        if auth_file.is_none() && !has_env {
            return None;
        }
        Some(Arc::new(OpenCodeQuota::new(
            platform.clone(),
            auth_file,
            Arc::clone(&self.clock),
        )))
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let data_dir = installation.details.get(OPENCODE_DIR_KEY)?.clone();
        let db_path = installation.details.get(OPENCODE_DB_KEY).cloned();
        let legacy_dir = installation.details.get(OPENCODE_LEGACY_KEY).cloned();
        if db_path.is_none() && legacy_dir.is_none() {
            return None;
        }
        Some(Arc::new(OpenCodeActivity::new(
            platform.clone(),
            data_dir,
            db_path,
            legacy_dir,
        )))
    }
}
