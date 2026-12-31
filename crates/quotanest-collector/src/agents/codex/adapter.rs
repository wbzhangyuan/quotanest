//! Codex 的 [`AgentAdapter`]：本机探测 + 额度 + 活动。
//!
//! 活动读 `<CODEX_HOME>/sessions` 下的 rollout 日志，翻译规则见
//! `docs/07-codex-activity.md`。
//!
//! 两点：[`CodexAdapter::new`] 必须收一个 `Arc<dyn Clock>`（生产给 `SystemClock`，
//! 测试给固定时钟）——**没有缺省值**，缺省值正是「时间源散在各处」的来路；
//! 端口要求 `info()` 返回借用，所以 [`AgentInfo`] 是字段而不是每次现造。

use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Clock, Platform, PortResult, QuotaCapability,
};

use crate::recipes::locate_executable;

use super::activity::{CodexActivity, CodexTranslator};
use super::quota::CodexQuota;

/// 数据目录的环境变量；非空时覆盖默认的 `~/.codex`。
const CODEX_HOME_ENV: &str = "CODEX_HOME";

/// `details` 里数据目录的键，额度能力据此拿到 `CODEX_HOME`。
const CODEX_HOME_DETAIL: &str = "codexHome";

/// 可执行文件名。
const EXECUTABLE_NAME: &str = "codex";

/// macOS 上带 Codex 二进制的应用包，按优先级排列。
const APP_BUNDLES: [&str; 2] = ["Codex.app", "ChatGPT.app"];

/// 数据目录下存放 rollout 日志的子目录，活动能力读它。
const SESSIONS_DIRECTORY: &str = "sessions";

/// Codex 的 adapter。`detect()` 与各能力之间不留 IO 状态；唯一跨探测留下的是翻译器，
/// 它只是 rollout 前缀的缓存。
pub struct CodexAdapter {
    info: AgentInfo,
    /// 额度读数的观测时间来源。
    clock: Arc<dyn Clock>,
    /// 每文件翻译状态（版本标记、当前模型、子回合）的工作副本。状态本身随游标往返，
    /// 每次读前从游标装回，所以换一个新翻译器也不丢状态；构造时建一个、每次 `activity()`
    /// 都交同一个，只是省掉每次探测新建。
    translator: Arc<CodexTranslator>,
}

impl CodexAdapter {
    /// 观测时间来源由调用方给：生产是 `SystemClock`，测试里是固定时钟。
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("codex", "Codex"),
            clock,
            translator: Arc::new(CodexTranslator::new()),
        }
    }

    /// 数据目录：环境变量 `CODEX_HOME` 非空时用它，否则 `~/.codex`。
    fn codex_home_of(platform: &Arc<dyn Platform>) -> String {
        if let Some(from_environment) = platform.environment().get(CODEX_HOME_ENV)
            && !from_environment.is_empty()
        {
            return from_environment.clone();
        }
        platform.paths().join(&[platform.paths().home(), ".codex"])
    }

    /// 与环境检测共用同一日志根目录，包括尚未装好客户端的情况。
    pub fn sessions_path(platform: &Arc<dyn Platform>) -> String {
        platform
            .paths()
            .join(&[&Self::codex_home_of(platform), SESSIONS_DIRECTORY])
    }

    /// 定位器的显式候选，顺序即优先级：应用包里的二进制最优先（macOS 上装了
    /// Codex.app / ChatGPT.app 就用它自带的），然后是几个常见的手装目录；都没有
    /// 才轮到定位器自己走搜索路径。
    fn explicit_candidates(platform: &Arc<dyn Platform>) -> Vec<String> {
        let paths = platform.paths();
        let mut candidates = Vec::new();
        for directory in paths.application_directories() {
            for bundle in APP_BUNDLES {
                // 新版桌面应用提供 codex-cli 包装入口，旧版直接放在 Resources。
                for layout in [&["codex-cli", "bin"][..], &[]] {
                    let mut segments = vec![directory.as_str(), bundle, "Contents", "Resources"];
                    segments.extend_from_slice(layout);
                    segments.push(EXECUTABLE_NAME);
                    candidates.push(paths.join(&segments));
                }
            }
        }
        candidates.push(paths.join(&[paths.home(), ".bun", "bin", EXECUTABLE_NAME]));
        candidates.push(paths.join(&[paths.home(), ".local", "bin", EXECUTABLE_NAME]));
        candidates.push(paths.join(&["/opt/homebrew/bin", EXECUTABLE_NAME]));
        candidates.push(paths.join(&["/usr/local/bin", EXECUTABLE_NAME]));
        candidates
    }
}

#[async_trait]
impl AgentAdapter for CodexAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let codex_home = Self::codex_home_of(platform);
        let candidates = Self::explicit_candidates(platform);
        let candidates: Vec<&str> = candidates.iter().map(String::as_str).collect();
        let executable =
            locate_executable(platform.as_ref(), &[EXECUTABLE_NAME], &candidates).await;
        // 仅余额查询依赖 app-server。卸载命令后仍可从转录重建本机账本。
        if executable.is_none() {
            let sessions = Self::sessions_path(platform);
            if !platform
                .fs()
                .stat(&sessions)
                .await
                .is_some_and(|info| info.is_directory)
            {
                return Ok(None);
            }
        }
        Ok(Some(Installation {
            executable,
            data_directories: vec![codex_home.clone()],
            // 版本号要另起进程问，本步不为它拉进程。
            version: None,
            details: [(CODEX_HOME_DETAIL.to_string(), codex_home)]
                .into_iter()
                .collect(),
        }))
    }

    /// 仅有转录的机器无需启动额度进程。
    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let executable = installation.executable.as_ref()?;
        let codex_home = installation
            .details
            .get(CODEX_HOME_DETAIL)
            .cloned()
            .unwrap_or_else(|| Self::codex_home_of(platform));
        Some(Arc::new(CodexQuota::new(
            platform.clone(),
            executable.clone(),
            codex_home,
            platform.environment().clone(),
            self.clock.clone(),
        )))
    }

    /// rollout 日志在 `<CODEX_HOME>/sessions` 下；`details` 里没有数据目录时按
    /// 默认的 `~/.codex` 现算一个，与 [`CodexAdapter::quota`] 同一条回退。
    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let codex_home = installation
            .details
            .get(CODEX_HOME_DETAIL)
            .cloned()
            .unwrap_or_else(|| Self::codex_home_of(platform));
        let sessions = platform
            .paths()
            .join(&[codex_home.as_str(), SESSIONS_DIRECTORY]);
        Some(Arc::new(CodexActivity::new(
            platform.clone(),
            sessions,
            Arc::clone(&self.translator),
        )))
    }
}
