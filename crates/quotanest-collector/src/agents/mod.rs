//! 各家 Agent 的 adapter。**只做「翻译」不做「判断」**：把自家日志翻成 core 的公共证据词汇，
//! 回合状态、额度归一化与告警、读取节奏、事件去重、报告组装都由 core 统一判定一次。

// Antigravity (agy)：活动 + 额度。
pub mod antigravity;
// Claude Code：额度 + 活动。
pub mod claude;
// Codex：额度 + 活动。
pub mod codex;
// 主流社区与 IDE Agent 集合（Gemini/Kimi/DeepSeek/GLM/Cline/Roo/Goose/Kiro/Amp/Droid/Qwen/Windsurf）。
pub mod community;
// GitHub Copilot：额度 + 活动。
pub mod copilot;
// Cursor：额度。
pub mod cursor;
// Gemini App（gemini.google.com）：本机浏览器扩展推送的纯数值额度快照。
pub mod gemini_app;
// Google AI Ultra（第三方）：Pi OAuth 只读月度共享池额度。
pub mod google_ai_ultra;
// 各家共用的 JSON 取值小工具，不认识任何一家的协议形状。
pub(crate) mod json;
// OpenCode：活动 + 可选额度。
pub mod opencode;
// Pi：活动。
pub mod pi;
// 所有 adapter 的列表，顺序决定报告里各 Agent 的顺序。
pub mod registry;

// 两家厂商**不**做 glob 再导出：它们各自都有 `quota` 与 `adapter` 子模块，压平到同一个
// 命名空间会撞名（rustc 的 `ambiguous_glob_reexports`）。调用方按
// `agents::claude::ClaudeAdapter` / `agents::codex::CodexAdapter` 取，路径里带着厂商，本来就更清楚。
//
// `registry` 是本模块唯一展开的：它只导出一个「所有 adapter 的列表」函数。
pub use self::registry::*;
