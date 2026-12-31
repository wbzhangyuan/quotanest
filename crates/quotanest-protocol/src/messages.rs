//! 传输协议：WebSocket 帧与 UDP 发现信标的唯一定义。
//!
//! 每个 WebSocket 文本帧是一个 JSON 对象，用 `type` 字段区分种类。
//! 客户端 → 服务端：`auth`（必须是第一帧）、`ping`。
//! 服务端 → 客户端：`hello`、`report`、`event`、`pong`、`error`。

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::models::UsageReport;
use crate::tags::{BeaconTag, VersionTag};

/// 协议常量。改这里等于改线协议，从客户端要跟着升级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protocol;

impl Protocol {
    /// 当前协议版本号。
    pub const VERSION: u32 = 1;
    /// 服务端默认监听的 WebSocket 端口。
    pub const DEFAULT_PORT: u16 = 47830;
    /// 局域网发现用的 UDP 广播端口。
    pub const DISCOVERY_PORT: u16 = 47831;
    /// WebSocket 路径。
    pub const WEBSOCKET_PATH: &'static str = "/ws";
    /// 局域网发现广播帧的 `type` 值。
    pub const BEACON_TYPE: &'static str = "quotanest-beacon";
}

/// 所有在线协议消息。`type` 是内部标签，**键序是标签在前、负载在后**——
/// 线上形态的夹具按字节比对，换成邻接标签或调整顺序都会让它们变红。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Message {
    /// 客户端发起连接后的第一帧，携带用于鉴权的 token。
    Auth {
        /// 鉴权 token。
        token: String,
    },
    /// 客户端发的心跳请求。
    Ping,
    /// 服务端对 [`Message::Ping`] 的回应。
    Pong,
    /// 鉴权成功后服务端下发的握手信息。
    #[serde(rename_all = "camelCase")]
    Hello {
        /// 服务端展示名。
        server_name: String,
        /// 服务端实例标识。
        server_id: String,
        /// 服务端使用的协议版本，通常是 [`Protocol::VERSION`]。
        protocol_version: u32,
    },
    /// 服务端下发的一份完整报告。
    Report {
        /// 报告内容。
        report: UsageReport,
    },
    /// 服务端下发的一条事件通知。
    Event {
        /// 事件内容。
        event: HudEvent,
    },
    /// 服务端下发的错误说明。
    Error {
        /// 错误说明文本。
        message: String,
    },
}

impl Message {
    /// 编码成一帧要发送的 JSON 文本（紧凑一行）。
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("协议模型只含可序列化的纯数据")
    }

    /// 把收到的一帧 JSON 文本解码成具体的消息类型；未知 `type` 会返回 `Err`。
    pub fn decode(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// 消息种类，对应 JSON 里的 `type` 字段。
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Auth { .. } => "auth",
            Self::Ping => "ping",
            Self::Pong => "pong",
            Self::Hello { .. } => "hello",
            Self::Report { .. } => "report",
            Self::Event { .. } => "event",
            Self::Error { .. } => "error",
        }
    }
}

/// 事件种类。序列化成 camelCase 的变体名。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub enum HudEventKind {
    /// 一个回合完成了。
    TurnCompleted,
    /// 某个额度窗口偏低。
    QuotaLow,
    /// 某个额度窗口已耗尽。
    QuotaExhausted,
}

/// 服务端判定值得通知用户的一件事。客户端只负责展示，从不重新推导。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct HudEvent {
    /// 事件种类。
    pub kind: HudEventKind,
    /// 该事件所属的 Agent 厂商。
    pub vendor: String,
    /// 事件发生时间（UTC）。
    #[serde(with = "crate::datetime::required")]
    #[schemars(with = "String")]
    #[ts(type = "string")]
    pub at: DateTime<Utc>,
    /// 标题，供客户端直接展示。
    pub title: String,
    /// 正文，未知时为 `None`。
    #[serde(default)]
    pub body: Option<String>,
    /// 关联的会话标识，未知时为 `None`。
    #[serde(default)]
    pub session_id: Option<String>,
}

/// 服务端在局域网上广播的 UDP 数据报内容，让客户端不用手输地址也能发现服务端。
///
/// 编码时带 `type` 与 `protocolVersion` 两个常量键，键序 type、protocolVersion、
/// serverId、serverName、port。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "camelCase")]
pub struct Beacon {
    /// 广播帧标记，恒为 [`Protocol::BEACON_TYPE`]。
    #[serde(rename = "type")]
    pub beacon_type: BeaconTag,
    /// 协议版本号，恒为 [`Protocol::VERSION`]；解析时不校验。
    #[serde(default)]
    pub protocol_version: VersionTag,
    /// 服务端实例标识。
    pub server_id: String,
    /// 服务端展示名。
    pub server_name: String,
    /// 服务端监听的端口。
    pub port: u16,
}

impl Beacon {
    /// 造一份广播内容。
    pub fn new(server_id: impl Into<String>, server_name: impl Into<String>, port: u16) -> Self {
        Self {
            beacon_type: BeaconTag,
            protocol_version: VersionTag,
            server_id: server_id.into(),
            server_name: server_name.into(),
            port,
        }
    }

    /// 编码成要广播的 JSON 文本（紧凑一行）。
    pub fn encode(&self) -> String {
        serde_json::to_string(self).expect("协议模型只含可序列化的纯数据")
    }

    /// 解析一份广播数据报；不是广播帧（或格式不对）时返回 `None`。
    pub fn decode(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}
