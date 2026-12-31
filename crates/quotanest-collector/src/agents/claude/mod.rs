//! Claude Code 的 adapter：额度走引擎，活动走转录。

// 拉起 claude 引擎问一次额度。
pub mod quota;
// 把转录行翻成证据。
pub mod activity;
// 把两项能力拼成一个 AgentAdapter。
pub mod adapter;

pub use self::activity::*;
pub use self::adapter::*;
pub use self::quota::*;

/// 厂商默认的两个通用窗口，形式为归一化后的 `vendor:id`。
/// core 选「5 小时 / 每周」摘要窗口时优先它们，但 id 的命名只属于 adapter，core 不写死。
pub const DEFAULT_WINDOW_IDS: &[&str] = &["claude:five_hour", "claude:seven_day"];
