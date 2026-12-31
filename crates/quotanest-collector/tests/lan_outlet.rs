//! 局域网出口的集成测试。
//!
//! 用真实的 HTTP / WebSocket 客户端连 127.0.0.1 上的随机端口测 [`LanOutlet`]。
//! 除了专门测信标的那两条，所有用例都关掉发现信标（`discovery: "false"`），
//! 测试进程不往局域网发 UDP。

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use futures_util::{SinkExt, StreamExt};
use quotanest_collector::outlets::lan::discovery::lan_addresses;
use quotanest_collector::outlets::lan::{LanOutlet, discovery_target};
use quotanest_core::ports::{Clock, Outlet, OutletContext, OutletStatus};
use quotanest_protocol::messages::{Beacon, HudEvent, HudEventKind, Message, Protocol};
use quotanest_protocol::models::UsageReport;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};

const TOKEN: &str = "good-token";
/// 单帧 / 单次响应的等待上限。
const WAIT: Duration = Duration::from_secs(5);

/// 发现端口是协议写死的常量，测里的接收端只能绑它。cargo 同一个测试二进制里
/// 各用例并行跑，两条信标用例会抢同一个 UDP 端口，所以用一把锁串起来。
/// 用异步锁：持锁期间要 await（起出口、等数据报），同步锁会把测试线程连同它的
/// 运行时一起堵死。
static DISCOVERY_PORT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// ---------------------------------------------------------------- 测试替身

/// 手动推进的时钟。
///
/// 本文件跑的是真网络 IO，不能开 `start_paused`——虚拟时钟一空闲就跳，
/// 超时全会立刻触发。出口只用 `now()`，所以一个最小的手动时钟就够了。
struct ManualClock {
    now: Mutex<DateTime<Utc>>,
}

impl ManualClock {
    fn new() -> Arc<Self> {
        Self::starting_at("2026-01-01T00:00:00Z".parse().expect("常量时刻"))
    }

    fn starting_at(start: DateTime<Utc>) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(start),
        })
    }

    fn advance(&self, delta: TimeDelta) {
        let mut now = self.now.lock().expect("测试时钟不会中毒");
        *now += delta;
    }
}

#[async_trait]
impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().expect("测试时钟不会中毒")
    }

    async fn sleep(&self, _: TimeDelta) {}
}

// ---------------------------------------------------------------- 脚手架

fn context(token: &str, clock: Arc<dyn Clock>, config: &[(&str, &str)]) -> OutletContext {
    OutletContext {
        config: config
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect::<BTreeMap<_, _>>(),
        ..OutletContext::new("server-1", "test-host", token, clock)
    }
}

/// 起一个绑在随机端口、关掉信标的出口。
async fn start_outlet() -> LanOutlet {
    start_outlet_with("0", ManualClock::new()).await
}

async fn start_outlet_with(port: &str, clock: Arc<ManualClock>) -> LanOutlet {
    let outlet = LanOutlet::new();
    outlet
        .start(context(
            TOKEN,
            clock,
            &[("port", port), ("discovery", "false")],
        ))
        .await
        .expect("出口应当起得来");
    outlet
}

fn report_at(iso: &str) -> Arc<UsageReport> {
    Arc::new(UsageReport::empty(iso.parse().expect("测试里的时刻是常量")))
}

fn generated_at(message: &Message) -> DateTime<Utc> {
    match message {
        Message::Report { report } => report.generated_at,
        other => panic!("期待一帧 report，收到 {}", other.type_name()),
    }
}

/// 连上、鉴权、读掉 hello，返回已经可以收广播的客户端。
async fn connect_authenticated(outlet: &LanOutlet) -> TestClient {
    let mut client = TestClient::connect(outlet.bound_port().expect("已启动的出口有端口")).await;
    client
        .send(&Message::Auth {
            token: TOKEN.to_string(),
        })
        .await;
    assert!(
        matches!(client.next().await, Message::Hello { .. }),
        "鉴权通过后第一帧必须是 hello"
    );
    client
}

/// 反复取状态直到满足 `predicate`，超时即失败。
/// **订阅要在触发动作之前建立**，否则会错过那一条状态。
async fn status_where(
    rx: &mut tokio::sync::broadcast::Receiver<OutletStatus>,
    predicate: impl Fn(&OutletStatus) -> bool,
) -> OutletStatus {
    tokio::time::timeout(WAIT, async {
        loop {
            match rx.recv().await {
                Ok(status) if predicate(&status) => return status,
                Ok(_) => continue,
                Err(error) => panic!("状态流断了：{error}"),
            }
        }
    })
    .await
    .expect("等不到期待的状态")
}

/// 一次 HTTP 响应的状态码与正文。用 `Connection: close` 自己拼请求行——
/// 三个 GET 不值得为它们拖一个 HTTP 客户端进来。
async fn http_get(port: u16, path: &str, token: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .expect("连得上出口的 HTTP 端口");
    let auth = token
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let request =
        format!("GET /{path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{auth}\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("写得出去");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("读得回来");
    let text = String::from_utf8(raw).expect("响应是 UTF-8");
    let (head, body) = text.split_once("\r\n\r\n").expect("响应有头体分隔");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .expect("状态行里有状态码");
    (status, body.to_string())
}

/// 真 WebSocket 客户端：按顺序取服务端回的帧，用例逐条断言。
struct TestClient {
    ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
}

impl TestClient {
    async fn connect(port: u16) -> Self {
        let url = format!(
            "ws://127.0.0.1:{port}{path}",
            path = Protocol::WEBSOCKET_PATH
        );
        let (ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .expect("握手应当成功");
        Self { ws }
    }

    async fn send(&mut self, message: &Message) {
        self.send_raw(&message.encode()).await;
    }

    async fn send_raw(&mut self, text: &str) {
        self.ws
            .send(WsMessage::Text(text.into()))
            .await
            .expect("发得出去");
    }

    /// 取下一帧文本并解码；超时或先收到关闭帧都让用例失败。
    async fn next(&mut self) -> Message {
        match self.next_frame().await {
            Some(WsMessage::Text(text)) => {
                Message::decode(text.as_str()).expect("服务端发的是合法协议帧")
            }
            other => panic!("期待一帧文本，收到 {other:?}"),
        }
    }

    /// 取下一帧非心跳帧。
    async fn next_frame(&mut self) -> Option<WsMessage> {
        tokio::time::timeout(WAIT, async {
            loop {
                match self.ws.next().await {
                    // tungstenite 自己应答 ping，这里跳过控制帧只看内容帧。
                    Some(Ok(WsMessage::Ping(_) | WsMessage::Pong(_))) => continue,
                    Some(Ok(frame)) => return Some(frame),
                    Some(Err(error)) => panic!("读帧出错：{error}"),
                    None => return None,
                }
            }
        })
        .await
        .expect("等不到下一帧")
    }

    /// 排空剩余的帧，返回对端给出的关闭码。
    async fn close_code(&mut self) -> Option<u16> {
        loop {
            match self.next_frame().await {
                Some(WsMessage::Close(frame)) => return frame.map(|f| u16::from(f.code)),
                Some(_) => continue,
                None => return None,
            }
        }
    }

    /// 确认收到关闭码后没有内容帧。底层连接可能在关闭握手期间中止。
    async fn expect_no_content_after_close(&mut self) {
        let frame = tokio::time::timeout(Duration::from_millis(300), self.ws.next()).await;
        match frame {
            // 超时：什么都没来，正是期待的结果。
            Err(_) => {}
            Ok(None) | Ok(Some(Ok(WsMessage::Close(_)))) => {}
            Ok(Some(Err(WsError::Io(error))))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::ConnectionAborted | std::io::ErrorKind::ConnectionReset
                ) => {}
            Ok(other) => panic!("不该再收到任何帧，却收到了 {other:?}"),
        }
    }

    async fn close(mut self) {
        let _ = self.ws.close(None).await;
    }
}

// ---------------------------------------------------------------- 用例

#[tokio::test]
async fn 错误token回unauthorized并以4001关闭且收不到任何广播() {
    let outlet = start_outlet().await;
    outlet.publish(report_at("2026-09-19T10:00:00Z"));

    let mut client = TestClient::connect(outlet.bound_port().unwrap()).await;
    client
        .send(&Message::Auth {
            token: "wrong-token".to_string(),
        })
        .await;

    match client.next().await {
        Message::Error { message } => assert_eq!(message, "unauthorized"),
        other => panic!("期待 error，收到 {}", other.type_name()),
    }
    assert_eq!(client.close_code().await, Some(4001));
    assert_eq!(outlet.connection_count(), 0);

    // 已经断开了，之后的广播一条都不该到。
    outlet.publish(report_at("2026-09-19T10:01:00Z"));
    outlet.emit(HudEvent {
        kind: HudEventKind::TurnCompleted,
        vendor: "claude".to_string(),
        at: "2026-09-19T10:01:00Z".parse().unwrap(),
        title: "不该收到".to_string(),
        body: None,
        session_id: None,
    });
    client.expect_no_content_after_close().await;

    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 正确token收到hello带服务端名称与id() {
    let outlet = start_outlet().await;
    let mut client = TestClient::connect(outlet.bound_port().unwrap()).await;
    client
        .send(&Message::Auth {
            token: TOKEN.to_string(),
        })
        .await;

    match client.next().await {
        Message::Hello {
            server_name,
            server_id,
            protocol_version,
        } => {
            assert_eq!(server_name, "test-host");
            assert_eq!(server_id, "server-1");
            assert_eq!(protocol_version, Protocol::VERSION);
        }
        other => panic!("期待 hello，收到 {}", other.type_name()),
    }

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 鉴权成功后紧跟着补发已publish过的最近一份报告() {
    let outlet = start_outlet().await;
    outlet.publish(report_at("2026-09-19T10:00:00Z"));
    outlet.publish(report_at("2026-09-19T10:05:00Z"));

    let mut client = TestClient::connect(outlet.bound_port().unwrap()).await;
    client
        .send(&Message::Auth {
            token: TOKEN.to_string(),
        })
        .await;

    assert!(matches!(client.next().await, Message::Hello { .. }));
    // 补发的是最近那一份，不是第一份。
    assert_eq!(
        generated_at(&client.next().await),
        "2026-09-19T10:05:00Z".parse::<DateTime<Utc>>().unwrap()
    );

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 还没有报告时鉴权只收到hello不补发空报告() {
    let outlet = start_outlet().await;
    let mut client = connect_authenticated(&outlet).await;

    client.send(&Message::Ping).await;
    // hello 之后直接就是 pong，中间没有 report。
    assert!(matches!(client.next().await, Message::Pong));

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn publish与emit广播给所有已鉴权客户端() {
    let outlet = start_outlet().await;
    let mut first = connect_authenticated(&outlet).await;
    let mut second = connect_authenticated(&outlet).await;
    assert_eq!(outlet.connection_count(), 2);

    outlet.publish(report_at("2026-09-19T11:00:00Z"));
    outlet.emit(HudEvent {
        kind: HudEventKind::QuotaLow,
        vendor: "codex".to_string(),
        at: "2026-09-19T11:00:01Z".parse().unwrap(),
        title: "额度偏低".to_string(),
        body: None,
        session_id: None,
    });

    for client in [&mut first, &mut second] {
        assert_eq!(
            generated_at(&client.next().await),
            "2026-09-19T11:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
        match client.next().await {
            Message::Event { event } => {
                assert_eq!(event.kind, HudEventKind::QuotaLow);
                assert_eq!(event.title, "额度偏低");
            }
            other => panic!("期待 event，收到 {}", other.type_name()),
        }
    }

    first.close().await;
    second.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 客户端刚断开就广播publish与emit不报错剩下的客户端照收() {
    let outlet = start_outlet().await;
    let leaving = connect_authenticated(&outlet).await;
    let mut staying = connect_authenticated(&outlet).await;

    leaving.close().await;
    // 不等服务端察觉：此刻它可能还以为那条连接活着，广播照样不该出问题。
    outlet.publish(report_at("2026-09-19T14:00:00Z"));
    outlet.emit(HudEvent {
        kind: HudEventKind::TurnCompleted,
        vendor: "claude".to_string(),
        at: "2026-09-19T14:00:01Z".parse().unwrap(),
        title: "回合完成".to_string(),
        body: None,
        session_id: None,
    });

    assert!(matches!(staying.next().await, Message::Report { .. }));
    assert!(matches!(staying.next().await, Message::Event { .. }));

    staying.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn ping回pong() {
    let outlet = start_outlet().await;
    let mut client = connect_authenticated(&outlet).await;

    client.send(&Message::Ping).await;
    assert!(matches!(client.next().await, Message::Pong));
    client.send(&Message::Ping).await;
    assert!(matches!(client.next().await, Message::Pong));

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 畸形消息回malformed连接不断之后照常工作() {
    let outlet = start_outlet().await;
    let mut client = connect_authenticated(&outlet).await;

    client.send_raw("{ 这不是 JSON").await;
    match client.next().await {
        Message::Error { message } => assert_eq!(message, "malformed message"),
        other => panic!("期待 error，收到 {}", other.type_name()),
    }

    // 连接还在：既没被关，也还留在广播名单里。
    assert_eq!(outlet.connection_count(), 1);
    client.send(&Message::Ping).await;
    assert!(matches!(client.next().await, Message::Pong));

    // 认得出 JSON 但 type 不认识，同样只是 malformed。
    client.send_raw(r#"{"type":"什么鬼"}"#).await;
    assert!(matches!(client.next().await, Message::Error { .. }));
    assert_eq!(outlet.connection_count(), 1);

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn get_report带对的bearer返回报告json带错的403还没报告时503() {
    let outlet = start_outlet().await;
    let port = outlet.bound_port().unwrap();

    assert_eq!(http_get(port, "report", Some(TOKEN)).await.0, 503);

    outlet.publish(report_at("2026-09-19T12:00:00Z"));

    assert_eq!(http_get(port, "report", Some("wrong-token")).await.0, 403);
    assert_eq!(http_get(port, "report", None).await.0, 403);

    let (status, body) = http_get(port, "report", Some(TOKEN)).await;
    assert_eq!(status, 200);
    let report: UsageReport = serde_json::from_str(&body).expect("正文是一份报告");
    assert_eq!(
        report.generated_at,
        "2026-09-19T12:00:00Z".parse::<DateTime<Utc>>().unwrap()
    );

    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn get_health不鉴权就返回ok未知路径404() {
    let outlet = start_outlet().await;
    let port = outlet.bound_port().unwrap();

    let (status, body) = http_get(port, "health", None).await;
    assert_eq!(status, 200);
    assert_eq!(body, "ok");

    assert_eq!(http_get(port, "nope", None).await.0, 404);

    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn status流连接数随连上断开变化广播后有last_success_at() {
    let clock = ManualClock::new();
    let outlet = start_outlet_with("0", clock.clone()).await;

    let mut rx = outlet.status();
    let client = connect_authenticated(&outlet).await;
    let one_up = status_where(&mut rx, |s| s.connections == 1).await;
    assert_eq!(one_up.outlet_id, "lan");
    assert_eq!(one_up.error, None);
    assert_eq!(one_up.last_success_at, None);

    outlet.publish(report_at("2026-09-19T13:00:00Z"));
    let after_publish = status_where(&mut rx, |s| s.last_success_at.is_some()).await;
    assert_eq!(after_publish.connections, 1);

    // 先把虚拟时间推走：断开若错误地重打一次时间戳，下面的相等断言就会挂。
    // 时钟不推进的话重打与不重打是同一个值，这条断言只剩「非空」的强度。
    clock.advance(TimeDelta::minutes(5));
    client.close().await;
    let zero = status_where(&mut rx, |s| s.connections == 0).await;
    // 断开不清掉上一次成功时间。
    assert_eq!(zero.last_success_at, after_publish.last_success_at);
    assert_eq!(outlet.connection_count(), 0);

    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn last_success_at取自注入的clock不是墙钟() {
    let clock = ManualClock::starting_at("2026-09-19T13:00:00Z".parse().unwrap());
    let outlet = start_outlet_with("0", clock).await;
    let client = connect_authenticated(&outlet).await;

    let mut rx = outlet.status();
    outlet.publish(report_at("2026-09-19T14:00:00Z"));
    let status = status_where(&mut rx, |s| s.last_success_at.is_some()).await;
    assert_eq!(
        status.last_success_at,
        Some("2026-09-19T13:00:00Z".parse::<DateTime<Utc>>().unwrap())
    );

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn stop之后同一端口能立刻被重新绑定() {
    let first = start_outlet().await;
    let port = first.bound_port().unwrap();
    let client = connect_authenticated(&first).await;
    client.close().await;
    first.stop().await.unwrap();
    assert_eq!(first.bound_port(), None);
    assert_eq!(first.connection_count(), 0);

    let second = start_outlet_with(&port.to_string(), ManualClock::new()).await;
    assert_eq!(second.bound_port(), Some(port));
    assert_eq!(http_get(port, "health", None).await.0, 200);

    second.stop().await.unwrap();
}

#[tokio::test]
async fn start与stop重复调用不报错第二次start不重新绑定() {
    let outlet = start_outlet().await;
    let port = outlet.bound_port().unwrap();

    // 第二次 start 是空操作：端口不变，也不会因为端口被自己占着而失败。
    outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", "0"), ("discovery", "false")],
        ))
        .await
        .unwrap();
    assert_eq!(outlet.bound_port(), Some(port));

    outlet.stop().await.unwrap();
    outlet.stop().await.unwrap();
    assert_eq!(outlet.bound_port(), None);
}

// ------------------------------------------------------------ 两条接缝用例

#[tokio::test]
async fn start之前publish的报告会在客户端鉴权后补发() {
    // Runtime 装配时「出口还没 start 就先 publish」是允许的：出口自己持有最近一份，
    // 等新客户端鉴权通过再补发。这条必须走得通，否则首轮采集的结果会丢。
    let outlet = LanOutlet::new();
    outlet.publish(report_at("2026-09-19T09:00:00Z"));
    assert_eq!(outlet.bound_port(), None);

    outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", "0"), ("discovery", "false")],
        ))
        .await
        .unwrap();

    let mut client = TestClient::connect(outlet.bound_port().unwrap()).await;
    client
        .send(&Message::Auth {
            token: TOKEN.to_string(),
        })
        .await;
    assert!(matches!(client.next().await, Message::Hello { .. }));
    assert_eq!(
        generated_at(&client.next().await),
        "2026-09-19T09:00:00Z".parse::<DateTime<Utc>>().unwrap()
    );

    client.close().await;
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 端口被占用时start返回错误且状态里留下原因() {
    // 先自己占住一个端口，再让出口去绑同一个。
    let squatter = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).await.unwrap();
    let port = squatter.local_addr().unwrap().port();

    let outlet = LanOutlet::new();
    let mut rx = outlet.status();
    let error = outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", &port.to_string()), ("discovery", "false")],
        ))
        .await
        .expect_err("端口占不到就不算启动成功");
    assert_eq!(error.summary, "OutletBindFailed");
    assert_eq!(outlet.bound_port(), None);
    let status = status_where(&mut rx, |s| s.error.is_some()).await;
    assert_eq!(status.connections, 0);

    // 没起来就不算在跑：换个端口还能再 start 一次。
    outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", "0"), ("discovery", "false")],
        ))
        .await
        .unwrap();
    assert!(outlet.bound_port().is_some());
    outlet.stop().await.unwrap();
    drop(squatter);
}

#[tokio::test]
async fn port配置不是合法端口号时start失败而不是悄悄退回默认端口() {
    let outlet = LanOutlet::new();
    let error = outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", "99999"), ("discovery", "false")],
        ))
        .await
        .expect_err("99999 当不了端口号");
    assert_eq!(error.summary, "OutletBindFailed");
    assert_eq!(outlet.bound_port(), None);
    // 这条路径一个套接字都没绑过，stop 不该出错。
    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn 开着发现时会按间隔广播信标信标里的端口是实际绑定到的那个() {
    let _guard = DISCOVERY_PORT.lock().await;
    // 先把接收端架起来，否则第一发可能赶在绑定之前。
    let receiver = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, Protocol::DISCOVERY_PORT))
        .await
        .expect("发现端口应当是空的；本机若跑着 quotanest 守护进程请先停掉");
    receiver.set_broadcast(true).unwrap();

    let outlet = LanOutlet::with_beacon_interval(Duration::from_millis(50));
    outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            // 发往回环：宿主能不能发受限广播（VPN、系统「本地网络」权限）与这条用例无关。
            &[
                ("port", "0"),
                ("discovery", "true"),
                ("discovery_target", "127.0.0.1"),
            ],
        ))
        .await
        .unwrap();
    let bound = outlet.bound_port().unwrap();

    let mut buffer = [0u8; 2048];
    let beacon = tokio::time::timeout(WAIT, async {
        loop {
            let (len, _) = receiver.recv_from(&mut buffer).await.expect("收得到数据报");
            let text = String::from_utf8_lossy(&buffer[..len]).to_string();
            if let Some(beacon) = Beacon::decode(&text)
                && beacon.server_id == "server-1"
            {
                return beacon;
            }
        }
    })
    .await
    .expect("等不到信标");

    assert_eq!(beacon.server_name, "test-host");
    // 信标里的端口必须是实际绑定到的那个，否则随机端口下客户端会连错。
    assert_eq!(beacon.port, bound);

    outlet.stop().await.unwrap();
}

/// `discovery_target` 缺省、空串、解析不了都退到受限广播；给回环就发回环。
#[test]
fn discovery_target_缺省空串与解析不了都是受限广播() {
    let config = |value: Option<&str>| -> std::collections::BTreeMap<String, String> {
        value
            .map(|value| [("discovery_target".to_string(), value.to_string())].into())
            .unwrap_or_default()
    };
    for value in [None, Some(""), Some("not-an-ip")] {
        assert_eq!(
            discovery_target(&config(value)),
            Ipv4Addr::BROADCAST,
            "{value:?}"
        );
    }
    assert_eq!(
        discovery_target(&config(Some("127.0.0.1"))),
        Ipv4Addr::LOCALHOST
    );
}

#[tokio::test]
async fn 关掉发现时一个信标都不发() {
    let _guard = DISCOVERY_PORT.lock().await;
    let receiver = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, Protocol::DISCOVERY_PORT))
        .await
        .expect("发现端口应当是空的；本机若跑着 quotanest 守护进程请先停掉");

    let outlet = LanOutlet::with_beacon_interval(Duration::from_millis(20));
    outlet
        .start(context(
            TOKEN,
            ManualClock::new(),
            &[("port", "0"), ("discovery", "false")],
        ))
        .await
        .unwrap();

    let mut buffer = [0u8; 2048];
    let got = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            let (len, _) = receiver.recv_from(&mut buffer).await.expect("收得到数据报");
            let text = String::from_utf8_lossy(&buffer[..len]).to_string();
            if let Some(beacon) = Beacon::decode(&text)
                && beacon.server_id == "server-1"
            {
                return beacon;
            }
        }
    })
    .await;
    assert!(got.is_err(), "discovery=false 时不该有信标发出去");

    outlet.stop().await.unwrap();
}

#[tokio::test]
async fn lan_addresses只给非回环的ipv4地址() {
    // 本机可能一块网卡都没有（离线），所以只能断言「没有回环、没有 IPv6」，
    // 不能断言非空——守护进程自己也是这么兜底的（空就退回 127.0.0.1）。
    for address in lan_addresses() {
        let parsed: Ipv4Addr = address.parse().expect("只给 IPv4 地址");
        assert!(
            !parsed.is_loopback(),
            "{address} 是回环地址，不该出现在列表里"
        );
    }
}

#[tokio::test]
async fn unread_client_is_disconnected_when_outgoing_backlog_fills() {
    let outlet = start_outlet().await;
    let mut client = connect_authenticated(&outlet).await;
    // 当前线程同步突发发布，客户端暂不读取；有界队列必须在本轮就淘汰慢连接。
    let report = report_at("2026-01-01T00:00:00Z");
    for _ in 0..256 {
        outlet.publish(report.clone());
    }
    assert_eq!(outlet.connection_count(), 0);
    tokio::time::timeout(WAIT, async {
        while let Some(Ok(frame)) = client.ws.next().await {
            if matches!(frame, WsMessage::Close(_)) {
                break;
            }
        }
    })
    .await
    .expect("队列溢出后应及时关闭真实套接字");
    tokio::time::timeout(WAIT, outlet.stop())
        .await
        .unwrap()
        .unwrap();
}
