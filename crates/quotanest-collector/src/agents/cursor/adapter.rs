//! Cursor 适配器：严格校验本机安装（命令、应用包或 `state.vscdb`），忽略孤立 `~/.cursor/hooks.json`。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::quota::CursorQuota;
use crate::recipes::locate_executable;

pub const CURSOR_CONFIG_DIR_ENV: &str = "CURSOR_CONFIG_DIR";
pub const CURSOR_VSCDB_KEY: &str = "stateVscdb";

pub struct CursorAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl CursorAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("cursor", "Cursor"),
            clock,
        }
    }

    fn vscdb_candidates(platform: &Arc<dyn Platform>) -> Vec<String> {
        let paths = platform.paths();
        let mut dirs = Vec::new();
        if let Some(configured) = platform.environment().get(CURSOR_CONFIG_DIR_ENV)
            && !configured.is_empty()
        {
            dirs.push(paths.join(&[configured, "User", "globalStorage", "state.vscdb"]));
        }
        dirs.push(paths.join(&[
            paths.home(),
            "Library",
            "Application Support",
            "Cursor",
            "User",
            "globalStorage",
            "state.vscdb",
        ]));
        dirs.push(paths.join(&[
            paths.home(),
            ".config",
            "Cursor",
            "User",
            "globalStorage",
            "state.vscdb",
        ]));
        if let Some(appdata) = platform.environment().get("APPDATA")
            && !appdata.is_empty()
        {
            dirs.push(paths.join(&[appdata, "Cursor", "User", "globalStorage", "state.vscdb"]));
        }
        dirs
    }
}

#[async_trait]
impl AgentAdapter for CursorAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let mut found_vscdb = None;
        for candidate in Self::vscdb_candidates(platform) {
            if platform.fs().exists(&candidate).await {
                found_vscdb = Some(candidate);
                break;
            }
        }

        let mut app_exists = false;
        for app_dir in paths.application_directories() {
            let app = paths.join(&[app_dir, "Cursor.app"]);
            if platform.fs().exists(&app).await {
                app_exists = true;
                break;
            }
        }

        let explicit = [
            "/Applications/Cursor.app/Contents/Resources/app/bin/cursor".to_string(),
            "/opt/homebrew/bin/cursor".to_string(),
            "/usr/local/bin/cursor".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["cursor"], &refs).await;

        if executable.is_none() && !app_exists && found_vscdb.is_none() {
            return Ok(None);
        }

        let mut details = BTreeMap::new();
        let mut data_directories = Vec::new();
        if let Some(vscdb) = found_vscdb {
            if let Some(parent) = std::path::Path::new(&vscdb).parent() {
                data_directories.push(parent.to_string_lossy().to_string());
            }
            details.insert(CURSOR_VSCDB_KEY.to_string(), vscdb);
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
        let vscdb = installation.details.get(CURSOR_VSCDB_KEY)?;
        Some(Arc::new(CursorQuota::new(
            platform.clone(),
            vscdb,
            Arc::clone(&self.clock),
        )))
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        None
    }
}
