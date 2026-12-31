//! Gemini App（`gemini.google.com`）适配器模块：读取本机浏览器扩展推送的纯数值快照。

pub mod adapter;
pub mod quota;

pub use adapter::GeminiAppAdapter;
pub use quota::{
    DEFAULT_WINDOW_IDS, GEMINI_APP_BRIDGE_DEFAULT_PORT, GEMINI_APP_BRIDGE_FILE_ENV,
    GEMINI_APP_BRIDGE_FILENAME, GeminiAppBridgePayload, GeminiAppBridgePool, GeminiAppQuota,
    bridge_snapshot_path, parse_gemini_app_bridge_snapshot, write_gemini_app_bridge_snapshot,
};
