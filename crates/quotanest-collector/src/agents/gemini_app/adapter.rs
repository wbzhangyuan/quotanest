//! Gemini App 的 [`AgentAdapter`]：探测本机浏览器扩展推送的快照并提供额度读取能力。
//!
//! 本来源为纯额度来源（无本地会话 Token 日志），仅在收到浏览器扩展推送的快照文件
//! （`<appData>/bridges/gemini-app-usage.json`）后视为已接入，未装扩展时保持安静不误报。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::quota::{GeminiAppQuota, bridge_snapshot_path};

/// [`Installation::details`] 的键：桥接快照文件路径。
pub const GEMINI_APP_BRIDGE_PATH_KEY: &str = "bridgeSnapshotPath";

/// Gemini App 适配器。无内部 IO 状态。
pub struct GeminiAppAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl GeminiAppAdapter {
    /// 厂商 id 与展示名固定为 `"gemini-app"` / `"Gemini App"`。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("gemini-app", "Gemini App"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for GeminiAppAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let snapshot_path = bridge_snapshot_path(platform);
        if !platform.fs().exists(&snapshot_path).await {
            return Ok(None);
        }
        Ok(Some(Installation {
            executable: None,
            data_directories: Vec::new(),
            version: None,
            details: BTreeMap::from([(GEMINI_APP_BRIDGE_PATH_KEY.to_string(), snapshot_path)]),
        }))
    }

    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let snapshot_path = installation
            .details
            .get(GEMINI_APP_BRIDGE_PATH_KEY)
            .cloned()
            .unwrap_or_else(|| bridge_snapshot_path(platform));
        Some(Arc::new(GeminiAppQuota::new(
            Arc::clone(platform),
            snapshot_path,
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
