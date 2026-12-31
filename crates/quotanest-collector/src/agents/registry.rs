//! 主客户端知道怎么读的所有 Agent。
//!
//! 新增一个 Agent：在 `agents/` 下建目录实现 core 的 [`AgentAdapter`] 端口，再到
//! 这里注册一行。检测「本机到底装没装」是 adapter 自己的事（`detect` 返回 `None`
//! 即未安装），core 的 Registry 会把没装的记成 notice，不报错。
//!
//! 这里返回的是 `Vec<Arc<dyn AgentAdapter>>`，每次调用现造一份：
//! adapter 自己无状态，造一份只是几次分配。**列表顺序决定报告里各 Agent 的顺序。**

use std::sync::Arc;

use quotanest_core::ports::{AgentAdapter, Clock};

use super::antigravity::adapter::AntigravityAdapter;
use super::claude::adapter::ClaudeAdapter;
use super::codex::adapter::CodexAdapter;
use super::community::{
    AmpAdapter, DeepSeekAdapter, DroidAdapter, GeminiAdapter, GlmAdapter, GooseAdapter,
    KimiAdapter, KiroAdapter, QwenAdapter, VsCodeExtensionAdapter, WindsurfAdapter,
};
use super::copilot::adapter::CopilotAdapter;
use super::cursor::adapter::CursorAdapter;
use super::gemini_app::adapter::GeminiAppAdapter;
use super::google_ai_ultra::adapter::GoogleAiUltraAdapter;
use super::opencode::adapter::OpenCodeAdapter;
use super::pi::adapter::PiAdapter;

/// 全部 adapter，**顺序即报告里各 Agent 出现的顺序**。
///
/// `clock` 是额度读数的观测时间来源，各家带额度能力的 adapter 共用同一个：
/// 生产由装配方传 `SystemClock` 进来，adapter 自己不取系统时间。
pub fn all_adapters(clock: Arc<dyn Clock>) -> Vec<Arc<dyn AgentAdapter>> {
    vec![
        Arc::new(ClaudeAdapter::new(clock.clone())),
        Arc::new(CodexAdapter::new(clock.clone())),
        Arc::new(AntigravityAdapter::new(clock.clone())),
        Arc::new(GeminiAppAdapter::new(clock.clone())),
        Arc::new(GoogleAiUltraAdapter::new(clock.clone())),
        Arc::new(PiAdapter::new()),
        Arc::new(OpenCodeAdapter::new(clock.clone())),
        Arc::new(GeminiAdapter::new()),
        Arc::new(CopilotAdapter::new(clock.clone())),
        Arc::new(CursorAdapter::new(clock.clone())),
        Arc::new(KimiAdapter::new(clock.clone())),
        Arc::new(DeepSeekAdapter::new(clock.clone())),
        Arc::new(GlmAdapter::new(clock)),
        Arc::new(VsCodeExtensionAdapter::cline()),
        Arc::new(VsCodeExtensionAdapter::roo()),
        Arc::new(GooseAdapter::new()),
        Arc::new(KiroAdapter::new()),
        Arc::new(AmpAdapter::new()),
        Arc::new(DroidAdapter::new()),
        Arc::new(QwenAdapter::new()),
        Arc::new(WindsurfAdapter::new()),
    ]
}
