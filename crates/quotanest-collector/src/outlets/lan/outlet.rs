// 局域网出口：core 的 `Outlet` 端口在本机局域网上的实现。
// 路由、鉴权与消息格式见 docs/04；出口不认识采集器，“最近一份报告”由出口自己持有
// （publish 存下、新客户端鉴权后补发）。发现信标直接复用 discovery.rs 的 DiscoveryBeacon。

use std::collections::{BTreeMap, HashMap};
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::{SinkExt, StreamExt};
use quotanest_core::ports::{Clock, Outlet, OutletContext, OutletStatus, PortError, PortResult};
use quotanest_protocol::messages::{HudEvent, Message, Protocol};
use quotanest_protocol::models::UsageReport;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;

use super::discovery::DiscoveryBeacon;
use crate::store::sqlite_store::SqliteStore;

/// 出口 id，配置里按它区分启用了哪些出口。
const OUTLET_ID: &str = "lan";

/// 状态流的缓冲深度。取 64 足够覆盖「订阅者还没轮到就又推了几条」的场景，
/// 超了只会让慢订阅者收到 `Lagged`，
/// 不影响出口本身——状态是纯展示用的。
const STATUS_CAPACITY: usize = 64;
/// 每条连接最多缓存这些帧；满了断开慢连接，不让采集线程等待网络。
const CLIENT_CAPACITY: usize = 32;
const SEND_TIMEOUT: Duration = Duration::from_secs(5);
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);

/// 局域网出口：在 [`Protocol::WEBSOCKET_PATH`] 上以 WebSocket 广播报告与事件，
/// 在 `/report` 上以 JSON 提供最近一份报告，`/health` 供探活；可选地用 UDP
/// 信标广播自己的存在。每个 WebSocket 连接必须先出示配对令牌才能收到广播。
///
/// 只负责“送到哪里”，不参与“该不该发、发什么”——那是核心的事。
pub struct LanOutlet {
    /// 发现信标的广播间隔，只为测试留出调节广播节奏的余地。
    beacon_interval: Duration,
    /// 连接处理任务要跟出口共享这份状态，所以单独拎成一个 `Arc`。
    inner: Arc<Inner>,
}

/// 信标发往的地址：出口配置的 `discovery_target`（IPv4 文本）。只给测试与特殊网络用，
/// 生产配置不暴露；缺省、空串或解析不了都是受限广播 `255.255.255.255`。
pub fn discovery_target(config: &BTreeMap<String, String>) -> Ipv4Addr {
    config
        .get("discovery_target")
        .and_then(|text| text.parse().ok())
        .unwrap_or(Ipv4Addr::BROADCAST)
}

/// 脱敏后的单条用量事件：供局域网跨设备去重汇总，绝不含文件路径、正文或明文会话 ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizedUsageEvent {
    /// 事件去重键摘要（SHA-256 前 16 字节十六进制）。
    pub k: String,
    /// 会话标识摘要（SHA-256 前 16 字节十六进制），缺省为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s: Option<String>,
    /// UTC 微秒 epoch。
    pub t: i64,
    pub v: String,
    pub m: String,
    pub i: u64,
    pub o: u64,
    pub r: u64,
    pub w: u64,
}

impl From<&quotanest_core::domain::UsageEvent> for SanitizedUsageEvent {
    fn from(event: &quotanest_core::domain::UsageEvent) -> Self {
        let session = event.session_id.as_deref().filter(|s| !s.trim().is_empty());
        // 旧版 Codex 的序号和行偏移都带机器绝对路径。只改汇总身份，保留原账本键。
        let stable_key = event.key.split_once(':').and_then(|(kind, rest)| {
            let (path, index) = rest.rsplit_once(':')?;
            if event.vendor != "codex"
                || !matches!(kind, "c" | "n")
                || index.parse::<u64>().is_err()
            {
                return None;
            }
            let name = path.rsplit(['/', '\\']).next()?;
            let identity = session.or_else(|| {
                (name.starts_with("rollout-") && name.ends_with(".jsonl")).then_some(name)
            })?;
            Some(format!("codex:{kind}:{identity}:{index}"))
        });
        Self {
            k: hash_usage_token(stable_key.as_deref().unwrap_or(&event.key)),
            s: session.map(hash_usage_token),
            t: event.at.timestamp_micros(),
            v: event.vendor.clone(),
            m: event.model.clone(),
            i: event.input,
            o: event.output,
            r: event.cache_read,
            w: event.cache_write,
        }
    }
}

/// `GET /usage-events` 的脱敏只读响应，支持按修订号跳过重复拉取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LanUsageEventsResponse {
    Retry,
    #[serde(rename_all = "camelCase")]
    Count {
        server_name: String,
        event_count: u64,
    },
    #[serde(rename_all = "camelCase")]
    Page {
        server_name: String,
        revision: String,
        min_at_us: Option<i64>,
        max_at_us: Option<i64>,
        events: Vec<SanitizedUsageEvent>,
        next_cursor: Option<i64>,
        generation: String,
        through: i64,
    },
    #[serde(rename_all = "camelCase")]
    Unchanged {
        server_id: String,
        server_name: String,
        revision: String,
    },
    #[serde(rename_all = "camelCase")]
    Changed {
        server_id: String,
        server_name: String,
        revision: String,
        min_at_us: Option<i64>,
        max_at_us: Option<i64>,
        events: Vec<SanitizedUsageEvent>,
    },
}

/// 将事件 key 或 session_id 转为 32 字符稳定摘要，用于跨设备幂等去重且不泄漏原始文本。
pub fn hash_usage_token(raw: &str) -> String {
    let digest = Sha256::digest(raw.as_bytes());
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

impl LanOutlet {
    /// 按 [`DiscoveryBeacon::DEFAULT_INTERVAL`] 广播信标。
    pub fn new() -> Self {
        Self::with_beacon_interval(DiscoveryBeacon::DEFAULT_INTERVAL)
    }

    /// 绑定只读存档，启用局域网 `GET /usage-events` 脱敏年度事件同步接口。
    pub fn with_store(store: Arc<SqliteStore>) -> Self {
        let outlet = Self::new();
        outlet.inner.lock().store = Some(store);
        outlet
    }

    /// 自定义信标间隔。
    pub fn with_beacon_interval(beacon_interval: Duration) -> Self {
        let (status_tx, _) = broadcast::channel(STATUS_CAPACITY);
        Self {
            beacon_interval,
            inner: Arc::new(Inner {
                status_tx,
                state: Mutex::new(OutletState::default()),
            }),
        }
    }

    /// [`Outlet::start`] 返回之后实际绑定到的端口，供守护进程打印连接地址用。
    /// 未启动（或已停止）时为 `None`；配置里写 `"0"` 时这里是内核分配的随机端口。
    pub fn bound_port(&self) -> Option<u16> {
        self.inner.lock().bound_port
    }

    /// 当前已鉴权、正在接收广播的客户端数。
    pub fn connection_count(&self) -> usize {
        self.inner.lock().authenticated_count()
    }
}

impl Default for LanOutlet {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Outlet for LanOutlet {
    fn id(&self) -> &str {
        OUTLET_ID
    }

    /// 绑定 HTTP / WebSocket 端口，并（除非关掉）启动发现信标。
    ///
    /// 认的配置项：`port`（缺省 [`Protocol::DEFAULT_PORT`]，`"0"` 表示由内核分配随机端口，
    /// 不是数字时退回缺省值）、`discovery`（`"false"` 关掉 UDP 广播）。
    /// 重复调用是空操作——已经在跑的服务不会被重新绑定。
    async fn start(&self, context: OutletContext) -> PortResult<()> {
        let configured = context.config.get("port").cloned();
        {
            let mut state = self.inner.lock();
            if state.running {
                return Ok(());
            }
            state.running = true;
            state.token = context.token.clone();
            state.server_id = context.server_id.clone();
            state.server_name = context.server_name.clone();
            state.clock = Some(context.clock.clone());
        }

        // 端口写错了照样能起来（不该因为一个笔误让守护进程起不来），但要在状态里
        // 留一句，否则用户只会看到「连不上」而想不到是自己把端口写坏了。
        let (port, port_notice) = match parse_port(configured.as_deref()) {
            ParsedPort::Port(port) => (port, None),
            ParsedPort::NotNumeric(raw) => (
                Protocol::DEFAULT_PORT,
                Some(format!(
                    "port 配置 \"{raw}\" 不是数字，已退回默认端口 {}",
                    Protocol::DEFAULT_PORT
                )),
            ),
            // 是数字但超出端口范围：当成绑定失败，而不是悄悄退回默认端口——
            // 用户写了 `--port 99999` 却连上了 47830，比起不来更难查。
            ParsedPort::OutOfRange(raw) => {
                return Err(self.fail_start(format!("port 配置 \"{raw}\" 不是合法端口号")));
            }
        };

        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).await {
            Ok(listener) => listener,
            Err(error) => {
                // 端口占不到就不算启动成功：状态里留下原因，让上层看得见，也允许改端口重试。
                return Err(self.fail_start(error.to_string()));
            }
        };
        let bound = listener
            .local_addr()
            .map_err(|error| self.fail_start(error.to_string()))?
            .port();

        // start 的 await 期间 stop 进来过：那时还没有服务任务可关，端口会一直占着。
        // 这里补一刀，把刚绑上的监听套接字就地丢掉。
        if !self.inner.lock().running {
            drop(listener);
            return Ok(());
        }

        let router = Router::new()
            // 路由只看路径不看方法（`POST /health` 一样返回 ok），
            // 所以一律用 `any`，别让 axum 替我们多加一条 405。
            .route(Protocol::WEBSOCKET_PATH, any(handle_websocket))
            .route("/report", any(handle_report))
            .route("/usage-events", any(handle_usage_events))
            .route("/health", any(handle_health))
            .fallback(handle_not_found)
            .with_state(self.inner.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        {
            let mut state = self.inner.lock();
            if !state.running {
                // spawn 与这次加锁之间又被 stop 插了一脚，把刚起来的服务收掉。
                task.abort();
                return Ok(());
            }
            state.serve_task = Some(task);
            state.bound_port = Some(bound);
            state.error = None;
            state.config_notice = port_notice;
        }

        if context.config.get("discovery").map(String::as_str) != Some("false") {
            let target = discovery_target(&context.config);
            // 信标里的端口必须是实际绑定到的那个，否则随机端口下客户端会连错。
            let beacon = DiscoveryBeacon::with_interval(
                quotanest_protocol::messages::Beacon::new(
                    context.server_id.clone(),
                    context.server_name.clone(),
                    bound,
                ),
                self.beacon_interval,
                target,
            );
            self.finish_beacon_start(beacon.start().await).await?;
            // start 的 await 期间又被 stop 插了一脚：不在跑就把信标停掉，不装进状态里。
            let mut state = self.inner.lock();
            if !state.running {
                drop(state);
                beacon.stop();
                return Ok(());
            }
            state.beacon = Some(beacon);
        }
        self.inner.emit_status(&self.inner.lock());
        Ok(())
    }

    /// 存下这份报告（供新客户端补发和 `GET /report` 用），再广播给所有已鉴权客户端。
    fn publish(&self, report: Arc<UsageReport>) {
        let text = Message::Report {
            report: (*report).clone(),
        }
        .encode();
        let mut state = self.inner.lock();
        state.latest = Some(report);
        self.inner.broadcast(state, text);
    }

    /// 只广播，不留存：事件是一次性的，晚连上的客户端不补发。
    fn emit(&self, event: HudEvent) {
        let text = Message::Event { event }.encode();
        let state = self.inner.lock();
        self.inner.broadcast(state, text);
    }

    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.inner.status_tx.subscribe()
    }

    /// 断开所有客户端、关闭 HTTP 服务与信标并释放端口（强制关闭，不等优雅收尾，
    /// 返回之后同一个端口可以立刻重新绑定）。重复调用不抛。
    async fn stop(&self) -> PortResult<()> {
        let (serve_task, beacon) = {
            let mut state = self.inner.lock();
            if !state.running && state.serve_task.is_none() {
                return Ok(());
            }
            state.running = false;
            let beacon = state.beacon.take();
            // 丢弃取消发送端会立即取消整个连接 future，包括正在等待的 socket.send。
            // 不排关闭帧、不排空积压，慢客户端不能延长停机。
            state.clients.clear();
            state.bound_port = None;
            state.config_notice = None;
            (state.serve_task.take(), beacon)
        };
        if let Some(beacon) = beacon {
            beacon.stop();
        }
        if let Some(task) = serve_task {
            // abort 之后 await 一下：任务真的被 drop 了，它持有的监听套接字才算释放，
            // 「stop() 之后同一端口能立刻被重新绑定」这条才成立。
            task.abort();
            let _ = task.await;
        }
        self.inner.emit_status(&self.inner.lock());
        Ok(())
    }
}

impl LanOutlet {
    async fn finish_beacon_start(&self, result: PortResult<()>) -> PortResult<()> {
        if let Err(error) = result {
            // HTTP 已经启动，当前出口尚未进入 Runtime 的成功列表，须自行回滚。
            let _ = self.stop().await;
            self.fail_start(error.to_string());
            return Err(error);
        }
        Ok(())
    }

    /// 启动失败的统一收尾：撤回 running、把原因记进状态、推一条状态，再返回端口错误。
    fn fail_start(&self, error: String) -> PortError {
        {
            let mut state = self.inner.lock();
            state.running = false;
            state.error = Some(error);
        }
        self.inner.emit_status(&self.inner.lock());
        PortError::new("OutletBindFailed")
    }
}

/// `port` 配置项解析出来的三种结果。
enum ParsedPort {
    /// 没配、或配了个合法端口号。
    Port(u16),
    /// 配了但根本不是数字，退回默认端口并留一句提示。
    NotNumeric(String),
    /// 是数字但不在 0..=65535 里。
    OutOfRange(String),
}

fn parse_port(configured: Option<&str>) -> ParsedPort {
    let Some(raw) = configured else {
        return ParsedPort::Port(Protocol::DEFAULT_PORT);
    };
    match raw.parse::<u16>() {
        Ok(port) => ParsedPort::Port(port),
        // 「不是数字」与「是数字但当不了端口号」两种坏法要分开报，
        // 否则会对着 "99999" 说它「不是数字」。
        Err(_) if raw.parse::<i64>().is_ok() => ParsedPort::OutOfRange(raw.to_string()),
        Err(_) => ParsedPort::NotNumeric(raw.to_string()),
    }
}

/// 一帧要发给某个客户端的内容。连接任务是唯一往套接字里写的人，
/// 其他线程（publish / emit / 鉴权应答）都只往这个队列里排，所以发送永远不阻塞，
/// 与 `Outlet` 端口「发送即忘」的语义对得上。
enum Outgoing {
    /// 一帧文本。
    Text(String),
    /// 发一帧关闭帧然后收摊。
    Close {
        /// WebSocket 关闭码。
        code: u16,
        /// 关闭原因。
        reason: &'static str,
    },
}

/// 一条还活着的连接。
struct Client {
    /// 往这条连接排帧用的队列。
    tx: mpsc::Sender<Outgoing>,
    /// 从名单摘除即取消连接；取消不经过可能已满的出站队列。
    _cancel: oneshot::Sender<()>,
    /// 是否已经鉴权通过。没鉴权的连接不进广播名单，也不算进连接数。
    authenticated: bool,
}

/// 出口的全部可变状态。所有改动都在同一把锁下做完，绝不跨 await 持锁。
#[derive(Default)]
struct OutletState {
    running: bool,
    token: String,
    server_id: String,
    server_name: String,
    /// 时钟端口，由 [`Outlet::start`] 从上下文里取；启动之前没有。
    clock: Option<Arc<dyn Clock>>,
    bound_port: Option<u16>,
    /// 最近一份报告：新客户端鉴权后补发，`GET /report` 也读它。
    latest: Option<Arc<UsageReport>>,
    /// 可选只读账本句柄：用于局域网 `GET /usage-events` 脱敏年度事件同步。
    store: Option<Arc<SqliteStore>>,
    last_success_at: Option<DateTime<Utc>>,
    /// 最近一次广播（或启动）的错误。非粘性：下一次广播成功就清掉。
    error: Option<String>,
    /// 配置本身的毛病，例如端口写成了非数字。粘性的：它不会因为广播成功而消失，
    /// 只有下一次 [`Outlet::start`] 才重算。
    config_notice: Option<String>,
    /// 所有还活着的连接（含尚未鉴权的），[`Outlet::stop`] 要把它们一起清掉。
    clients: HashMap<u64, Client>,
    next_client_id: u64,
    serve_task: Option<JoinHandle<()>>,
    beacon: Option<DiscoveryBeacon>,
}

impl OutletState {
    fn authenticated_count(&self) -> usize {
        self.clients.values().filter(|c| c.authenticated).count()
    }
}

/// 出口与各条连接任务共享的部分。
struct Inner {
    status_tx: broadcast::Sender<OutletStatus>,
    state: Mutex<OutletState>,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, OutletState> {
        // 这把锁只在同步片段里持有，临界区内没有 await，也没有会 panic 的代码，
        // 所以不会中毒；真中毒了说明有别的 bug，直接炸比带着半截状态跑下去好。
        self.state.lock().expect("出口状态锁不跨 await，不会中毒")
    }

    fn emit_status(&self, state: &OutletState) {
        let _ = self.status_tx.send(OutletStatus {
            outlet_id: OUTLET_ID.to_string(),
            connections: state.authenticated_count() as u32,
            last_success_at: state.last_success_at,
            // 广播错误优先；没有广播错误时把配置的毛病顶上来，它不该被一次成功广播盖掉。
            error: state.error.clone().or_else(|| state.config_notice.clone()),
        });
    }

    /// 把一帧文本发给所有已鉴权连接。拿着调用方已经持有的锁，省一次加解锁，
    /// 也保证「存下最近一份报告」与「广播这一份」之间插不进别的状态改动。
    fn broadcast(&self, mut state: MutexGuard<'_, OutletState>, text: String) {
        let mut delivered = 0usize;
        let mut failure: Option<String> = None;
        let mut dead: Vec<u64> = Vec::new();
        for (id, client) in state.clients.iter().filter(|(_, c)| c.authenticated) {
            if client.tx.try_send(Outgoing::Text(text.clone())).is_ok() {
                delivered += 1;
            } else {
                // 已断开或积压超过上限的连接就地摘除，取消信号会中止正在发送的帧。
                // 不把慢连接的压力传回核心，也不继续缓存后续报告。
                failure = Some("客户端连接已关闭或发送队列已满".to_string());
                dead.push(*id);
            }
        }
        for id in dead {
            state.clients.remove(&id);
        }
        // “成功”指真的送出去了；一个客户端都没有时不算成功，但状态照推一条。
        if delivered > 0 {
            state.last_success_at = state.clock.as_ref().map(|clock| clock.now());
        }
        state.error = failure;
        self.emit_status(&state);
    }

    /// 登记一条新连接（尚未鉴权），返回它的 id 与出帧队列的接收端。
    fn add_client(&self) -> Option<(u64, mpsc::Receiver<Outgoing>, oneshot::Receiver<()>)> {
        let (tx, rx) = mpsc::channel(CLIENT_CAPACITY);
        let (cancel, cancelled) = oneshot::channel();
        let mut state = self.lock();
        // 升级请求可能在 stop 之后才进入回调，不能留下无人管理的连接。
        if !state.running {
            return None;
        }
        let id = state.next_client_id;
        state.next_client_id += 1;
        state.clients.insert(
            id,
            Client {
                tx,
                _cancel: cancel,
                authenticated: false,
            },
        );
        Some((id, rx, cancelled))
    }

    /// 所有应答也走有界队列；畸形消息或 ping 洪泛不能另开无界路径。
    fn enqueue(&self, state: &mut OutletState, id: u64, outgoing: Outgoing) {
        if state
            .clients
            .get(&id)
            .is_some_and(|client| client.tx.try_send(outgoing).is_err())
        {
            state.clients.remove(&id);
            state.error = Some("客户端连接已关闭或发送队列已满".into());
            self.emit_status(state);
        }
    }

    /// 把一条连接从名单里摘掉。没鉴权过的连接断开不改变连接数，不必推状态。
    fn remove_client(&self, id: u64) {
        let mut state = self.lock();
        if state
            .clients
            .remove(&id)
            .is_some_and(|client| client.authenticated)
        {
            self.emit_status(&state);
        }
    }

    /// 处理一条从客户端收到的文本帧。全程同步，只往队列里排帧，不做任何 IO。
    fn on_text(&self, id: u64, text: &str) {
        let mut state = self.lock();
        let Some(client) = state.clients.get(&id) else {
            return;
        };
        let authenticated = client.authenticated;

        let message = match Message::decode(text) {
            Ok(message) => message,
            Err(_) => {
                self.enqueue(
                    &mut state,
                    id,
                    Outgoing::Text(
                        Message::Error {
                            message: "malformed message".to_string(),
                        }
                        .encode(),
                    ),
                );
                return;
            }
        };

        // 每个连接必须做的第一件事是鉴权：在鉴权成功之前，除了 auth 之外的任何消息
        // 都会被当成鉴权失败，连接也不会进广播名单（也就收不到广播）。
        if !authenticated {
            match &message {
                Message::Auth { token } if *token == state.token => {
                    if let Some(client) = state.clients.get_mut(&id) {
                        client.authenticated = true;
                    }
                    let hello = Message::Hello {
                        server_name: state.server_name.clone(),
                        server_id: state.server_id.clone(),
                        protocol_version: Protocol::VERSION,
                    }
                    .encode();
                    self.enqueue(&mut state, id, Outgoing::Text(hello));
                    // 鉴权成功立即补发存下的那份报告，客户端不用等下一次变化才有数据。
                    if let Some(report) = state.latest.clone() {
                        self.enqueue(
                            &mut state,
                            id,
                            Outgoing::Text(
                                Message::Report {
                                    report: (*report).clone(),
                                }
                                .encode(),
                            ),
                        );
                    }
                    self.emit_status(&state);
                }
                _ => {
                    self.enqueue(
                        &mut state,
                        id,
                        Outgoing::Text(
                            Message::Error {
                                message: "unauthorized".to_string(),
                            }
                            .encode(),
                        ),
                    );
                    self.enqueue(
                        &mut state,
                        id,
                        Outgoing::Close {
                            code: 4001,
                            reason: "unauthorized",
                        },
                    );
                }
            }
            return;
        }

        if matches!(message, Message::Ping) {
            self.enqueue(&mut state, id, Outgoing::Text(Message::Pong.encode()));
        }
    }
}

// 路由分三类：/ws 升级成 WebSocket 长连接；/report 是一次性拉取（需要 Bearer
// 令牌，因为它不经过 WebSocket 握手时的鉴权流程）；/health 供探活用，不鉴权。

async fn handle_websocket(
    AxumState(inner): AxumState<Arc<Inner>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    upgrade.on_upgrade(move |socket| serve_client(socket, inner))
}

async fn handle_report(AxumState(inner): AxumState<Arc<Inner>>, headers: HeaderMap) -> Response {
    let (expected, report) = {
        let state = inner.lock();
        (format!("Bearer {}", state.token), state.latest.clone())
    };
    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if presented != Some(expected.as_str()) {
        return (StatusCode::FORBIDDEN, "bad token").into_response();
    }
    let Some(report) = report else {
        return (StatusCode::SERVICE_UNAVAILABLE, "no report yet").into_response();
    };
    let body = serde_json::to_string(&*report).expect("报告只含可序列化的纯数据");
    (
        StatusCode::OK,
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        body,
    )
        .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageEventsQuery {
    start: String,
    end: String,
    #[serde(default)]
    known_revision: Option<String>,
    cursor: Option<i64>,
    base: Option<String>,
    range_end: Option<String>,
    #[serde(default)]
    count_only: bool,
}

async fn handle_usage_events(
    AxumState(inner): AxumState<Arc<Inner>>,
    headers: HeaderMap,
    Query(query): Query<UsageEventsQuery>,
) -> Response {
    let (expected, store, server_id, server_name) = {
        let state = inner.lock();
        (
            format!("Bearer {}", state.token),
            state.store.clone(),
            state.server_id.clone(),
            state.server_name.clone(),
        )
    };
    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if presented != Some(expected.as_str()) {
        return (StatusCode::FORBIDDEN, "bad token").into_response();
    }
    let Some(store) = store else {
        return (StatusCode::SERVICE_UNAVAILABLE, "store unavailable").into_response();
    };
    let Ok(start) = DateTime::parse_from_rfc3339(&query.start).map(|at| at.to_utc()) else {
        return (StatusCode::BAD_REQUEST, "invalid start").into_response();
    };
    let Ok(end) = DateTime::parse_from_rfc3339(query.range_end.as_ref().unwrap_or(&query.end))
        .map(|at| at.to_utc())
    else {
        return (StatusCode::BAD_REQUEST, "invalid end").into_response();
    };
    if start >= end || end - start > TimeDelta::days(368) {
        return (StatusCode::BAD_REQUEST, "range exceeds one year").into_response();
    }
    let known_revision = query.known_revision.filter(|value| value.len() <= 64);

    let payload = tokio::task::spawn_blocking(move || {
        if query.count_only {
            return LanUsageEventsResponse::Count {
                server_name,
                event_count: store.usage_event_count(start, end),
            };
        }
        let before = store.snapshot_revision();
        let revision = hash_usage_token(&format!(
            "{}:{}:{}:{}",
            server_id,
            before,
            start.timestamp_micros(),
            end.timestamp_micros()
        ));
        if known_revision.as_deref() == Some(revision.as_str()) {
            return LanUsageEventsResponse::Unchanged {
                server_id,
                server_name,
                revision,
            };
        }
        let bounds = store.usage_time_bounds();
        if let Some(cursor) = query.cursor {
            const LIMIT: u32 = 8192;
            let generation = hash_usage_token(&format!(
                "{server_id}:{}:{}:{}",
                store.append_generation(),
                start.timestamp_micros(),
                end.timestamp_micros()
            ));
            let cursor = if query.base.as_ref() == Some(&generation) {
                cursor.max(0)
            } else {
                0
            };
            let mut rows = store.usage_page(start, end, cursor, LIMIT + 1);
            let next_cursor = if rows.len() > LIMIT as usize {
                rows.pop();
                rows.last().map(|(cursor, _)| *cursor)
            } else {
                None
            };
            if before != store.snapshot_revision() {
                return LanUsageEventsResponse::Retry;
            }
            return LanUsageEventsResponse::Page {
                server_name,
                revision,
                next_cursor,
                generation,
                through: rows.last().map_or(cursor, |(id, _)| *id),
                min_at_us: bounds.map(|(lo, _)| lo.timestamp_micros()),
                max_at_us: bounds.map(|(_, hi)| hi.timestamp_micros()),
                events: rows
                    .iter()
                    .map(|(_, event)| SanitizedUsageEvent::from(event))
                    .collect(),
            };
        }
        let events = store
            .usage_events_between(start, end)
            .iter()
            .map(SanitizedUsageEvent::from)
            .collect();
        LanUsageEventsResponse::Changed {
            server_id,
            server_name,
            revision,
            min_at_us: bounds.map(|(lo, _)| lo.timestamp_micros()),
            max_at_us: bounds.map(|(_, hi)| hi.timestamp_micros()),
            events,
        }
    })
    .await;

    match payload {
        Ok(response) => {
            let body = serde_json::to_string(&response).expect("脱敏年度事件可序列化");
            (
                StatusCode::OK,
                [(axum::http::header::CONTENT_TYPE, "application/json")],
                body,
            )
                .into_response()
        }
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "store query failed").into_response(),
    }
}

async fn handle_health() -> Response {
    (StatusCode::OK, "ok").into_response()
}

async fn handle_not_found() -> Response {
    (StatusCode::NOT_FOUND, "not found").into_response()
}

/// 一条 WebSocket 连接的生命周期：一边收客户端的帧交给 [`Inner::on_text`]，
/// 一边把队列里排好的帧写出去。任何一头断了就收摊，并把自己从名单里摘掉。
async fn serve_client(socket: WebSocket, inner: Arc<Inner>) {
    let Some((id, mut rx, cancelled)) = inner.add_client() else {
        return;
    };
    let (mut sink, mut stream) = socket.split();
    let session = async {
        loop {
            tokio::select! {
                outgoing = rx.recv() => {
                    let (message, closing) = match outgoing {
                        Some(Outgoing::Text(text)) => (WsMessage::Text(text.into()), false),
                        Some(Outgoing::Close { code, reason }) =>
                            (WsMessage::Close(Some(CloseFrame { code, reason: reason.into() })), true),
                        None => break,
                    };
                    if send_frame(&mut sink, message).await.is_err() || closing { break; }
                },
                incoming = stream.next() => match incoming {
                    Some(Ok(WsMessage::Text(text))) => inner.on_text(id, text.as_str()),
                    Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {},
                },
            }
        }
    };
    let authentication_deadline = async {
        tokio::time::sleep(AUTH_TIMEOUT).await;
        let authenticated = inner
            .lock()
            .clients
            .get(&id)
            .is_some_and(|client| client.authenticated);
        if authenticated {
            std::future::pending::<()>().await;
        }
    };
    // 取消在发送 future 外层竞速，即使 sink 永远不可写，stop/溢出仍能立即断开。
    tokio::select! {
        biased;
        _ = cancelled => {},
        _ = authentication_deadline => {},
        _ = session => {},
    }
    inner.remove_client(id);
}

async fn send_frame<S: futures_util::Sink<WsMessage> + Unpin>(
    sink: &mut S,
    message: WsMessage,
) -> Result<(), ()> {
    tokio::time::timeout(SEND_TIMEOUT, sink.send(message))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}

mod startup_tests {
    #[tokio::test]
    async fn beacon_failure_releases_the_tcp_listener_and_allows_retry() {
        use super::*;
        use quotanest_core::testing::{FixedClock, fixtures::t0};

        let outlet = LanOutlet::new();
        let context = OutletContext {
            config: BTreeMap::from([
                ("port".into(), "0".into()),
                ("discovery".into(), "false".into()),
            ]),
            ..OutletContext::new(
                "test-server",
                "test",
                "test-token",
                Arc::new(FixedClock::new(t0())),
            )
        };
        outlet.start(context.clone()).await.unwrap();
        let port = outlet.bound_port().unwrap();
        let result = outlet
            .finish_beacon_start(Err(PortError::new("BeaconBindFailed")))
            .await;
        assert!(result.is_err());
        assert_eq!(outlet.bound_port(), None);
        assert!(!outlet.inner.lock().running);
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .await
            .unwrap();
        drop(listener);
        outlet.start(context).await.unwrap();
        assert!(outlet.bound_port().is_some());
        outlet.stop().await.unwrap();
    }
}
