//! 局域网出口：WebSocket 数据通道加 UDP 发现信标。

// UDP 信标的编解码与广播。
pub mod discovery;
// WebSocket 服务与 Outlet 端口实现。
pub mod outlet;

pub use self::discovery::*;
pub use self::outlet::*;
