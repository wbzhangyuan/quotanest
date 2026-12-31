//! 出口：同一份报告的不同去处。

// 局域网：WebSocket 服务加 UDP 发现信标，协议见 docs/04。
pub mod lan;

pub use self::lan::*;
