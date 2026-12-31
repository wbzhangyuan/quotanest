//! GitHub Copilot 适配器模块。

pub mod activity;
pub mod adapter;
pub mod quota;

pub use self::activity::{CopilotActivity, translate_copilot_record};
pub use self::adapter::CopilotAdapter;
pub use self::quota::{CopilotQuota, DEFAULT_WINDOW_IDS, parse_copilot_user_quota};
