//! Google AI Ultra（第三方）[`AgentAdapter`]：探测本机 Pi `google-ai-ultra` OAuth 登录态并提供只读额度能力。
//!
//! 仅在 `<PI_CODING_AGENT_DIR 或 ~/.pi/agent>/auth.json` 中存在 `google-ai-ultra` OAuth 条目时视为已接入，
//! 未登录过该渠道时保持安静不误报；已登录过但 7 天 OAuth 授权过期时保持可检测并在读取阶段给出中文重新登录提示。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use super::quota::{
    GoogleAiUltraQuota, has_pi_google_ai_ultra_entry, locate_pi_executable, pi_auth_path,
};

/// [`Installation::details`] 键：Pi `auth.json` 路径（不含任何凭据内容）。
pub const GOOGLE_AI_ULTRA_AUTH_PATH_KEY: &str = "authPath";

/// Google AI Ultra 第三方月度额度适配器（无本地会话采集能力）。
pub struct GoogleAiUltraAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl GoogleAiUltraAdapter {
    /// 厂商 id 与展示名固定为 `"google-ai-ultra"` / `"Google AI Ultra (第三方)"`。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("google-ai-ultra", "Google AI Ultra (第三方)"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for GoogleAiUltraAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let auth_path = pi_auth_path(platform);
        if !platform.fs().exists(&auth_path).await {
            return Ok(None);
        }
        let Ok(raw_auth) = platform.fs().read_as_string(&auth_path).await else {
            return Ok(None);
        };
        if !has_pi_google_ai_ultra_entry(&raw_auth) {
            return Ok(None);
        }

        let executable = locate_pi_executable(platform).await;
        Ok(Some(Installation {
            executable,
            data_directories: Vec::new(),
            version: None,
            details: BTreeMap::from([(GOOGLE_AI_ULTRA_AUTH_PATH_KEY.to_string(), auth_path)]),
        }))
    }

    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let auth_path = installation
            .details
            .get(GOOGLE_AI_ULTRA_AUTH_PATH_KEY)
            .cloned()
            .unwrap_or_else(|| pi_auth_path(platform));
        Some(Arc::new(GoogleAiUltraQuota::new(
            Arc::clone(platform),
            auth_path,
            installation.executable.clone(),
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
