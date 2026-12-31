//! QuotaNest 服务端与客户端共用的报告模型与传输协议。
//!
//! 线协议的唯一定义在这里。字节形状由 `protocol/fixtures/` 下的黄金夹具钉住，
//! 比对方式见 `crates/quotanest-protocol/tests/golden.rs`：
//! 读夹具 → 反序列化 → 重新序列化 → 与文件字节相等。
//!
//! 三条不变量：
//! - 日期一律 ISO 8601 UTC 字符串，末尾是 `Z`，小数恒为六位（微秒），
//!   例如 `2026-09-19T05:54:34.583134Z`。形状由 [`datetime::format`] 唯一决定，
//!   不要在别处自己拼；
//! - token 数是整数，从不四舍五入；
//! - 可选字段一律显式写 `null`，键永远在，键序固定。

#![deny(missing_docs)]

pub mod datetime;
pub mod duration;
pub mod messages;
pub mod models;
pub mod tags;

pub use messages::{Beacon, HudEvent, HudEventKind, Message, Protocol};
pub use models::{
    AccountInfo, QuotaWindow, Session, TokenBucket, TokenDelta, Turn, TurnState, UsageReport,
};
pub use tags::{BeaconTag, VersionTag};
