//! Codex 的 adapter：额度 + 活动。

// JSON-RPC 读额度。
pub mod quota;
// 读 rollout 日志翻成公共证据词汇，见 docs/07-codex-activity.md。
pub mod activity;
// 拼成一个 AgentAdapter。
pub mod adapter;

pub use self::activity::*;
pub use self::adapter::*;
pub use self::quota::*;

/// 厂商默认的两个通用窗口（primary 为 5 小时、secondary 为每周），形式为归一化后的 `vendor:id`。
/// core 选摘要窗口时优先它们，但 id 的命名只属于 adapter，core 不写死。
pub const DEFAULT_WINDOW_IDS: &[&str] = &["codex:primary", "codex:secondary"];
