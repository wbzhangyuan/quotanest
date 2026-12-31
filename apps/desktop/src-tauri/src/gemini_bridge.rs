//! Gemini App 本机回环桥接接收器：仅监听 `127.0.0.1`，接收配套浏览器扩展推送的
//! 纯数值额度快照并原子落盘，随即触发采集运行时刷新。
//!
//! 安全边界（见 `docs/34-gemini-app-bridge.md`）：
//! 1. 仅绑定回环地址 `127.0.0.1`（默认端口 `47835`，可用 `QUOTANEST_BRIDGE_PORT` 覆盖）；
//! 2. `POST /api/v1/gemini-app/usage` 严格要求浏览器扩展 `Origin`（如 `chrome-extension://`），
//!    拒绝普通网页跨站调用；
//! 3. 请求体上限 64 KiB，按白名单结构反序列化，不接收、不存储任何 Cookie、Token 或网页正文。

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    CONTENT_TYPE, ORIGIN,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use quotanest_collector::agents::gemini_app::{
    GEMINI_APP_BRIDGE_DEFAULT_PORT, GeminiAppBridgePayload, bridge_snapshot_path,
    write_gemini_app_bridge_snapshot,
};
use quotanest_collector::wiring::CollectorAssembly;
use serde_json::json;
use tauri::AppHandle;
use tokio::net::TcpListener;

use crate::commands;

/// 覆盖桥接监听端口的环境变量；设为 `0` 时显式禁用桥接监听。
const BRIDGE_PORT_ENV: &str = "QUOTANEST_BRIDGE_PORT";

/// 单次推送最大请求体（64 KiB，纯数值快照通常不足 1 KiB）。
const MAX_BODY_BYTES: usize = 64 * 1024;

/// 桥接服务内部共享状态。
#[derive(Clone)]
struct BridgeState {
    snapshot_path: PathBuf,
    on_updated: Arc<dyn Fn() + Send + Sync>,
}

/// 在后台启动 Gemini App 本机回环接收服务。端口占用仅打日志，不阻塞桌面主应用启动。
pub fn start(app: AppHandle, assembly: Arc<CollectorAssembly>) {
    let Some(port) = configured_port() else {
        eprintln!("[desktop] {BRIDGE_PORT_ENV}=0，已禁用 Gemini App 浏览器桥接监听");
        return;
    };
    let snapshot_path = PathBuf::from(bridge_snapshot_path(assembly.runtime().platform()));
    let on_updated: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let app = app.clone();
        let assembly = Arc::clone(&assembly);
        tauri::async_runtime::spawn(async move {
            assembly.runtime().refresh().await;
            commands::push_status(&app);
        });
    });

    tauri::async_runtime::spawn(async move {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = match TcpListener::bind(addr).await {
            Ok(listener) => listener,
            Err(error) => {
                eprintln!("[desktop] Gemini App 浏览器桥接端口 {addr} 绑定失败：{error}");
                return;
            }
        };
        let bound = listener.local_addr().unwrap_or(addr);
        eprintln!("[desktop] Gemini App 浏览器桥接已监听 http://{bound}");
        let router = build_router(snapshot_path, on_updated);
        if let Err(error) = axum::serve(listener, router).await {
            eprintln!("[desktop] Gemini App 浏览器桥接服务异常退出：{error}");
        }
    });
}

/// 构造桥接 HTTP 路由（独立暴露以便集成测试直接验证鉴权、落盘与错误码）。
pub fn build_router(snapshot_path: PathBuf, on_updated: Arc<dyn Fn() + Send + Sync>) -> Router {
    let state = BridgeState {
        snapshot_path,
        on_updated,
    };
    Router::new()
        .route("/health", get(handle_health))
        .route(
            "/api/v1/gemini-app/usage",
            post(handle_usage_push).options(handle_usage_preflight),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

/// 判断请求头中的 `Origin` 是否属于合法浏览器扩展源。
pub fn is_allowed_extension_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.contains(['\r', '\n', ' ']) {
        return false;
    }
    [
        "chrome-extension://",
        "moz-extension://",
        "edge-extension://",
        "safari-web-extension://",
        "extension://",
    ]
    .iter()
    .any(|prefix| trimmed.starts_with(prefix) && trimmed.len() > prefix.len())
}

fn configured_port() -> Option<u16> {
    let Ok(raw) = std::env::var(BRIDGE_PORT_ENV) else {
        return Some(GEMINI_APP_BRIDGE_DEFAULT_PORT);
    };
    match raw.trim().parse::<u16>() {
        Ok(0) => None,
        Ok(port) => Some(port),
        Err(_) => {
            eprintln!(
                "[desktop] {BRIDGE_PORT_ENV} 不是有效端口号（收到 \"{raw}\"），回退默认端口 {GEMINI_APP_BRIDGE_DEFAULT_PORT}"
            );
            Some(GEMINI_APP_BRIDGE_DEFAULT_PORT)
        }
    }
}

fn extract_extension_origin(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(ORIGIN)?.to_str().ok()?;
    is_allowed_extension_origin(raw).then(|| raw.trim().to_string())
}

fn attach_cors_headers(response: &mut Response, origin: &str) {
    if let Ok(value) = HeaderValue::from_str(origin) {
        response
            .headers_mut()
            .insert(ACCESS_CONTROL_ALLOW_ORIGIN, value);
        response.headers_mut().insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        response.headers_mut().insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("Content-Type"),
        );
    }
}

fn json_response(status: StatusCode, value: serde_json::Value, origin: Option<&str>) -> Response {
    let mut response = (
        status,
        [(CONTENT_TYPE, "application/json; charset=utf-8")],
        value.to_string(),
    )
        .into_response();
    if let Some(origin) = origin {
        attach_cors_headers(&mut response, origin);
    }
    response
}

async fn handle_health(headers: HeaderMap) -> Response {
    let origin = extract_extension_origin(&headers);
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "service": "quotanest-gemini-bridge",
            "version": env!("CARGO_PKG_VERSION"),
        }),
        origin.as_deref(),
    )
}

async fn handle_usage_preflight(headers: HeaderMap) -> Response {
    let Some(origin) = extract_extension_origin(&headers) else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "ok": false, "error": "仅允许浏览器扩展访问本机桥接接口" }),
            None,
        );
    };
    let mut response = StatusCode::NO_CONTENT.into_response();
    attach_cors_headers(&mut response, &origin);
    response
}

async fn handle_usage_push(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let Some(origin) = extract_extension_origin(&headers) else {
        return json_response(
            StatusCode::FORBIDDEN,
            json!({ "ok": false, "error": "缺少或非法的扩展 Origin，拒绝写入" }),
            None,
        );
    };
    let payload: GeminiAppBridgePayload = match serde_json::from_slice(&body) {
        Ok(payload) => payload,
        Err(error) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "ok": false, "error": format!("JSON 解析失败：{error}") }),
                Some(&origin),
            );
        }
    };
    if let Err(reason) = payload.validate() {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({ "ok": false, "error": reason }),
            Some(&origin),
        );
    }
    if let Err(reason) = write_gemini_app_bridge_snapshot(&state.snapshot_path, &payload) {
        return json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "ok": false, "error": reason }),
            Some(&origin),
        );
    }
    (state.on_updated)();
    json_response(
        StatusCode::OK,
        json!({
            "ok": true,
            "pools": payload.pools.len(),
            "fetchedAt": payload.fetched_at,
        }),
        Some(&origin),
    )
}
