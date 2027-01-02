//! 出口端口：报告或事件可以去往的某个地方。局域网直连客户端、云端中继、
//! 本机 UI，其实是同一份报告发往不同目的地。

use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_protocol::messages::HudEvent;
use quotanest_protocol::models::UsageReport;
use tokio::sync::broadcast;

use super::{Clock, PortResult};

/// 一个出口的实现：知道怎么把核心组装好的报告和事件送到某个具体去处，
/// 但不参与判断「该不该发」「发什么」——那是核心的事。
///
/// 出口的每个回调（`start` / `stop`，以及首轮采集时就会到来的 `publish` / `emit`）
/// 都可能在 `Runtime` 持有生命周期锁时被调用：实现里**不得反过来调** `Runtime` 的
/// `start` / `stop`，同步方法里 `block_on` 它们也不行，否则当场死锁。
/// 出口起不来就返回 `Err`，由 `Runtime` 决定怎么收场。
#[async_trait]
pub trait Outlet: Send + Sync {
    /// 出口实例的稳定标识，用于配置里区分启用的多个出口。
    fn id(&self) -> &str;

    /// 用给定上下文启动这个出口（建立连接、绑定端口等），幂等地准备好接收数据。
    async fn start(&self, context: OutletContext) -> PortResult<()>;

    /// 发送即忘：具体什么时候、用什么方式真正发出去，由出口自己决定
    /// （比如可以攒批、可以等客户端连上再补发最新一份）。
    ///
    /// 同一份报告要发给每个出口，所以传 `Arc`：出口想留住最新一份就克隆句柄，
    /// 不必各自深拷贝一份报告。
    fn publish(&self, report: Arc<UsageReport>);

    /// 推送一条事件（回合完成、额度告警等），语义同样是发送即忘。
    fn emit(&self, event: HudEvent);
    /// 额度通知在采集时绑定账号。默认出口仍只传输原始 HUD 事件。
    fn emit_for_account(&self, event: HudEvent, _account_key: Option<String>) {
        self.emit(event);
    }

    /// 出口自身状态流：连接数、最近一次成功时间、错误信息，供诊断和 UI 展示。
    ///
    /// 每调一次就是一次新订阅，只收得到订阅之后的状态。
    /// 应用层不消费它，它是给 server 与 UI 用的。
    fn status(&self) -> broadcast::Receiver<OutletStatus>;

    /// 停止这个出口，释放它持有的连接/资源。
    async fn stop(&self) -> PortResult<()>;
}

/// 出口启动时需要的上下文：服务端身份和配对令牌，出口私有配置。
#[derive(Clone)]
pub struct OutletContext {
    /// 服务端的稳定 id（跨重启不变），用于客户端识别是不是同一台服务端。
    pub server_id: String,
    /// 展示给用户看的服务端名称，默认取主机名。
    pub server_name: String,
    /// 配对令牌：客户端连接时必须先出示这个令牌才能通过鉴权。
    pub token: String,

    /// 时钟端口：出口要取「现在」（例如记录一次成功广播的时间）一律走它，
    /// 不许直接读系统时间——那样测试没法断言「什么时候」。
    ///
    /// **不参与相等性、哈希与 [`fmt::Debug`]**：它是一个协作者，不是这个值的一部分。
    pub clock: Arc<dyn Clock>,

    /// 出口私有的设置项，例如中继出口需要的中继地址。
    pub config: BTreeMap<String, String>,
}

impl OutletContext {
    /// 三个身份字段加时钟是必填；私有配置默认为空，要填就用
    /// `OutletContext { config, ..OutletContext::new(..) }`。
    pub fn new(
        server_id: impl Into<String>,
        server_name: impl Into<String>,
        token: impl Into<String>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            server_id: server_id.into(),
            server_name: server_name.into(),
            token: token.into(),
            clock,
            config: BTreeMap::new(),
        }
    }
}

impl PartialEq for OutletContext {
    fn eq(&self, other: &Self) -> bool {
        self.server_id == other.server_id
            && self.server_name == other.server_name
            && self.token == other.token
            && self.config == other.config
    }
}

impl Eq for OutletContext {}

impl Hash for OutletContext {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.server_id.hash(state);
        self.server_name.hash(state);
        self.token.hash(state);
        self.config.hash(state);
    }
}

impl fmt::Debug for OutletContext {
    /// 不含 clock：它是协作者，印出来只会是个没有意义的指针。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "OutletContext(serverId: {}, serverName: {}, token: {}, config: {:?})",
            self.server_id, self.server_name, self.token, self.config
        )
    }
}

/// 单个出口的运行状态快照，用于 UI/日志展示，不参与业务判定。
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct OutletStatus {
    /// 对应 [`Outlet::id`]。
    pub outlet_id: String,
    /// 当前连接数（例如局域网出口上挂着的 WebSocket 客户端数）。
    pub connections: u32,
    /// 最近一次成功发送/连接的时间，UTC；从未成功过则为 `None`。
    pub last_success_at: Option<DateTime<Utc>>,
    /// 最近一次错误的描述；没有错误则为 `None`。
    pub error: Option<String>,
}

impl OutletStatus {
    /// 只有出口 id 是必填，其余取默认值：0 连接、没成功过、没出错。
    pub fn new(outlet_id: impl Into<String>) -> Self {
        Self {
            outlet_id: outlet_id.into(),
            connections: 0,
            last_success_at: None,
            error: None,
        }
    }
}

impl fmt::Debug for OutletStatus {
    /// 印出四个字段，便于在日志里直接读出口的健康状况。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "OutletStatus(outletId: {}, connections: {}, lastSuccessAt: {:?}, error: {:?})",
            self.outlet_id, self.connections, self.last_success_at, self.error
        )
    }
}
