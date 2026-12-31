//! Cursor 适配器模块。

pub mod adapter;
pub mod quota;

pub use self::adapter::CursorAdapter;
pub use self::quota::{
    CursorQuota, DEFAULT_WINDOW_IDS, parse_cursor_usage_summary, read_cursor_auth_from_vscdb,
};
