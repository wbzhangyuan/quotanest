//! Antigravity (agy) 的 adapter、额度与活动能力。
//!
//! 活动读取桌面端 `<ANTIGRAVITY_HOME>/brain`、CLI 端 `~/.gemini/antigravity-cli/brain`
//! 及 Orca 托管会话目录 `orca/agy-sessions/<session>/brain` 下的 `transcript.jsonl`，
//! 额度调用官方 `agy -p /usage --output-format json`，
//! 规则见 `docs/27-antigravity-activity.md`。

pub mod activity;
pub mod adapter;
pub mod quota;

pub use self::activity::*;
pub use self::adapter::*;
pub use self::quota::*;
