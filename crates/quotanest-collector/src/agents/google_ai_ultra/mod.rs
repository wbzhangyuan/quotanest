//! Google AI Ultra 第三方应用（Pi `/login google-ai-ultra`）只读月度额度适配。
//!
//! 仅提供只读月度共享池额度查询，与 `antigravity`、`gemini-app`、`gemini` CLI 及付费
//! `GEMINI_API_KEY` 严格隔离；不采集本地会话日志（Pi 本地 Token 仍由 `pi` 适配器负责）。

pub mod adapter;
pub mod quota;

pub use adapter::{GOOGLE_AI_ULTRA_AUTH_PATH_KEY, GoogleAiUltraAdapter};
pub use quota::{
    DEFAULT_WINDOW_IDS, GOOGLE_AI_ULTRA_PROVIDER_KEY, GOOGLE_AI_ULTRA_QUOTA_URL,
    GoogleAiUltraQuota, PiOAuthCredential, RELOGIN_HINT, has_pi_google_ai_ultra_entry,
    parse_google_ai_ultra_quota, parse_pi_google_ai_ultra_auth, pi_auth_path,
};
