//! Gemini App 本机回环桥接接收器的集成测试：覆盖 Origin 白名单、预检、落盘与错误校验。

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use quotanest_desktop::gemini_bridge::{build_router, is_allowed_extension_origin};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn send_raw(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("连得上本机桥接端口");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("写得出 HTTP 请求");
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .await
        .expect("读得出 HTTP 响应");
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn 只放行合法浏览器扩展源() {
    assert!(is_allowed_extension_origin(
        "chrome-extension://abcdefghijklmnopabcdefghijklmnop"
    ));
    assert!(is_allowed_extension_origin(
        "moz-extension://12345678-1234-1234-1234-1234567890ab"
    ));
    assert!(is_allowed_extension_origin(
        "edge-extension://abcdefghijklmnopabcdefghijklmnop"
    ));
    assert!(!is_allowed_extension_origin("https://evil.example.com"));
    assert!(!is_allowed_extension_origin("http://127.0.0.1:3000"));
    assert!(!is_allowed_extension_origin("null"));
    assert!(!is_allowed_extension_origin("chrome-extension://"));
}

#[tokio::test]
async fn 拒绝普通网页源并接受扩展源写入快照后触发刷新() {
    let dir = tempfile::TempDir::new().expect("建得出临时目录");
    let snapshot_path = dir.path().join("bridges/gemini-app-usage.json");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    let router = build_router(
        snapshot_path.clone(),
        Arc::new(move || {
            hits_clone.fetch_add(1, Ordering::SeqCst);
        }),
    );

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("绑得上随机回环端口");
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    // 1. /health 探活成功
    let health = send_raw(
        addr,
        &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    assert!(health.contains("quotanest-gemini-bridge"), "{health}");

    // 2. 普通网页 Origin 必须被 403 拒绝
    let body = r#"{"fetchedAt":"2026-12-16T02:00:00Z","tier":"TIER1","pools":[{"poolType":"GXU_FIVE_HOURLY","percentageUsed":0.25,"windowRefreshesAt":"2026-12-16T07:00:00Z"}]}"#;
    let forbidden = send_raw(
        addr,
        &format!(
            "POST /api/v1/gemini-app/usage HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(forbidden.starts_with("HTTP/1.1 403"), "{forbidden}");
    assert!(!snapshot_path.exists());
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // 3. OPTIONS 预检放行合法扩展并带回 CORS 头
    let preflight = send_raw(
        addr,
        &format!(
            "OPTIONS /api/v1/gemini-app/usage HTTP/1.1\r\nHost: {addr}\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nConnection: close\r\n\r\n"
        ),
    )
    .await;
    assert!(preflight.starts_with("HTTP/1.1 204"), "{preflight}");
    assert!(
        preflight.contains(
            "access-control-allow-origin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ),
        "{preflight}"
    );

    // 4. 合法扩展 Origin 成功写入快照并触发刷新回调
    let ok = send_raw(
        addr,
        &format!(
            "POST /api/v1/gemini-app/usage HTTP/1.1\r\nHost: {addr}\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    )
    .await;
    assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
    assert!(snapshot_path.exists());
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // 5. 非法时间格式返回 400
    let bad_body = r#"{"fetchedAt":"not-a-date","pools":[]}"#;
    let bad = send_raw(
        addr,
        &format!(
            "POST /api/v1/gemini-app/usage HTTP/1.1\r\nHost: {addr}\r\nOrigin: chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_body}",
            bad_body.len()
        ),
    )
    .await;
    assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    server.abort();
}
