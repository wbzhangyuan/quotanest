//! 局域网跨设备配对存储与只读拉取客户端：仅限私网/回环地址，配对令牌单独以 0600 权限落盘且不回传前端。

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use quotanest_collector::outlets::lan::{
    LanUsageEventsResponse, SanitizedUsageEvent, hash_usage_token,
};
use quotanest_collector::platform::restrict_to_owner;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use ts_rs::TS;

const FILE_NAME: &str = "lan-peers.json";
const MAX_PEERS: usize = 16;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const READ_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_RESPONSE_BYTES: usize = 48 * 1024 * 1024;

/// 磁盘持久化记录（含配对令牌，权限 0600，绝不直接序列化给前端）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredLanPeer {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub token: String,
    pub enabled: bool,
}

/// 暴露给前端与插件的脱敏设备视图（不含明文配对令牌）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LanPeerInfo {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub enabled: bool,
    pub has_token: bool,
}

impl From<&StoredLanPeer> for LanPeerInfo {
    fn from(peer: &StoredLanPeer) -> Self {
        Self {
            id: peer.id.clone(),
            name: peer.name.clone(),
            host: peer.host.clone(),
            port: peer.port,
            enabled: peer.enabled,
            has_token: !peer.token.is_empty(),
        }
    }
}

/// 新增或编辑局域网设备的入参。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LanPeerUpsert {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

/// 局域网设备连通性探测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LanPeerProbeResult {
    pub ok: bool,
    pub server_name: Option<String>,
    pub event_count: Option<u64>,
    pub message: String,
}

/// 年度总结中单台已启用远端设备的同步状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AnnualPeerStatus {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    /// `"online"` | `"cached"` | `"offline"` | `"error"`
    pub status: String,
    pub event_count: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct CachedPeerYear {
    revision: String,
    legacy: bool,
    generation: String,
    through: i64,
    min_at_us: Option<i64>,
    max_at_us: Option<i64>,
    events: PeerPages,
}

/// 分页共享不可变内容，追加记录时仅复制页指针。
#[derive(Debug, Clone, Default)]
pub struct PeerPages {
    pub(crate) pages: Vec<Arc<Vec<SanitizedUsageEvent>>>,
}
impl PeerPages {
    pub fn len(&self) -> usize {
        self.pages.iter().map(|p| p.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.pages.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = &SanitizedUsageEvent> {
        self.pages.iter().flat_map(|p| p.iter())
    }
    pub fn shares_prefix(&self, old: &Self) -> bool {
        self.pages.len() >= old.pages.len()
            && self
                .pages
                .iter()
                .zip(&old.pages)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

type CacheKey = (String, String, i64, i64);

fn peer_cache() -> &'static Mutex<HashMap<CacheKey, CachedPeerYear>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, CachedPeerYear>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn store_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn peers_file(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|dir| dir.join(FILE_NAME))
        .map_err(|error| format!("无法定位应用数据目录：{error}"))
}

/// 仅允许私有局域网、Tailscale CGNAT、回环或 `.local` 主机名，阻止把配对令牌误发至公网。
pub fn validate_lan_host(raw: &str) -> Result<String, String> {
    let host = raw.trim().trim_matches('[').trim_matches(']');
    if host.is_empty() || host.len() > 253 {
        return Err("局域网地址不能为空且长度不能超过 253 字符".into());
    }
    if host
        .chars()
        .any(|ch| ch.is_whitespace() || ch == '/' || ch == '?' || ch == '#' || ch == '@')
    {
        return Err("局域网地址不能包含路径或空格，只需填写 IP 或主机名".into());
    }
    if host.eq_ignore_ascii_case("localhost") {
        return Ok("localhost".into());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_private_or_local_ip(ip) {
            return Ok(ip.to_string());
        }
        return Err("仅支持私有局域网（如 192.168.x.x / 10.x.x.x / 172.16–31.x.x / 100.64.x.x）或本机回环地址".into());
    }
    if host.to_ascii_lowercase().ends_with(".local")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Ok(host.to_string());
    }
    Err("仅支持私有局域网 IP、Tailscale IP、localhost 或 .local 局域网主机名".into())
}

fn is_private_or_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_private_ipv4(v4),
        IpAddr::V6(v6) => is_private_ipv6(v6),
    }
}

fn is_private_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, _, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        // RFC 6598 CGNAT（含 Tailscale 100.64.0.0/10）
        || (a == 100 && (64..=127).contains(&b))
}

fn is_private_ipv6(v6: Ipv6Addr) -> bool {
    let seg0 = v6.segments()[0];
    v6.is_loopback() || (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80
}

pub fn load_peers_from_path(path: &Path) -> Result<Vec<StoredLanPeer>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("读取局域网设备配置失败：{error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("读取局域网设备配置失败：{error}")),
    }
}

pub fn save_peers_to_path(path: &Path, peers: &[StoredLanPeer]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("无法创建配置目录：{error}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(peers)
        .map_err(|error| format!("序列化局域网设备配置失败：{error}"))?;
    std::fs::write(&tmp, bytes).map_err(|error| format!("写入局域网设备配置失败：{error}"))?;
    let _ = restrict_to_owner(&tmp);
    std::fs::rename(&tmp, path).map_err(|error| format!("保存局域网设备配置失败：{error}"))?;
    let _ = restrict_to_owner(path);
    Ok(())
}

pub fn upsert_peer_in_path(path: &Path, input: LanPeerUpsert) -> Result<Vec<LanPeerInfo>, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("设备名称不能为空且不超过 40 个字符".into());
    }
    let host = validate_lan_host(&input.host)?;
    if input.port == 0 {
        return Err("端口必须是 1 至 65535 的有效端口号".into());
    }
    let token_input = input.token.map(|value| value.trim().to_string());

    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut peers = load_peers_from_path(path)?;

    if let Some(id) = input.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Some(existing) = peers.iter_mut().find(|p| p.id == id) else {
            return Err("未找到要更新的局域网设备".into());
        };
        existing.name = name;
        existing.host = host;
        existing.port = input.port;
        if let Some(next_token) = token_input.filter(|s| !s.is_empty()) {
            existing.token = next_token;
        }
        if let Some(enabled) = input.enabled {
            existing.enabled = enabled;
        }
    } else {
        if peers.len() >= MAX_PEERS {
            return Err(format!("最多配置 {MAX_PEERS} 台局域网设备"));
        }
        let token = token_input.filter(|s| !s.is_empty()).ok_or_else(|| {
            "新增设备必须填写配对令牌（见该设备的 ~/.quotanest/config.json）".to_string()
        })?;
        if peers
            .iter()
            .any(|p| p.host.eq_ignore_ascii_case(&host) && p.port == input.port)
        {
            return Err("相同地址与端口的局域网设备已存在".into());
        }
        let id = format!("peer-{}", chrono::Utc::now().timestamp_micros());
        peers.push(StoredLanPeer {
            id,
            name,
            host,
            port: input.port,
            token,
            enabled: input.enabled.unwrap_or(true),
        });
    }

    save_peers_to_path(path, &peers)?;
    if let Some(id) = input.id.as_deref()
        && let Ok(mut cache) = peer_cache().lock()
    {
        cache.retain(|(peer_id, ..), _| peer_id != id.trim());
    }
    Ok(peers.iter().map(LanPeerInfo::from).collect())
}

pub fn remove_peer_in_path(path: &Path, id: &str) -> Result<Vec<LanPeerInfo>, String> {
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    let mut peers = load_peers_from_path(path)?;
    let before = peers.len();
    peers.retain(|peer| peer.id != id);
    if peers.len() == before {
        return Err("未找到指定的局域网设备".into());
    }
    save_peers_to_path(path, &peers)?;
    if let Ok(mut cache) = peer_cache().lock() {
        cache.retain(|(peer_id, ..), _| peer_id != id);
    }
    Ok(peers.iter().map(LanPeerInfo::from).collect())
}

pub fn list_peers(app: &AppHandle) -> Result<Vec<LanPeerInfo>, String> {
    let path = peers_file(app)?;
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    Ok(load_peers_from_path(&path)?
        .iter()
        .map(LanPeerInfo::from)
        .collect())
}

pub fn load_stored_peers(app: &AppHandle) -> Result<Vec<StoredLanPeer>, String> {
    let path = peers_file(app)?;
    let _guard = store_lock().lock().unwrap_or_else(|e| e.into_inner());
    load_peers_from_path(&path)
}

pub fn upsert_peer(app: &AppHandle, input: LanPeerUpsert) -> Result<Vec<LanPeerInfo>, String> {
    let path = peers_file(app)?;
    upsert_peer_in_path(&path, input)
}

pub fn remove_peer(app: &AppHandle, id: &str) -> Result<Vec<LanPeerInfo>, String> {
    let path = peers_file(app)?;
    remove_peer_in_path(&path, id)
}

/// 通过原生 TCP 执行极简 HTTP/1.1 GET 请求，避免引入额外重型 HTTP 依赖。
pub async fn http_get_json(
    host: &str,
    port: u16,
    path_and_query: &str,
    bearer_token: Option<&str>,
) -> Result<(u16, Vec<u8>), String> {
    let safe_host = validate_lan_host(host)?;
    let addr = if safe_host.contains(':') {
        format!("[{safe_host}]:{port}")
    } else {
        format!("{safe_host}:{port}")
    };
    let mut stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| "连接超时，请确认该设备在线且局域网端口可达".to_string())?
        .map_err(|error| format!("无法连接设备（{error}）"))?;

    let host_header = if safe_host.contains(':') {
        format!("[{safe_host}]:{port}")
    } else {
        format!("{safe_host}:{port}")
    };
    let mut request = format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nAccept: application/json\r\nConnection: close\r\n"
    );
    if let Some(token) = bearer_token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");

    tokio::time::timeout(CONNECT_TIMEOUT, stream.write_all(request.as_bytes()))
        .await
        .map_err(|_| "发送请求超时".to_string())?
        .map_err(|error| format!("发送请求失败：{error}"))?;

    let mut raw = Vec::new();
    let read_result = tokio::time::timeout(READ_TIMEOUT, async {
        let mut buf = [0_u8; 16 * 1024];
        loop {
            let n = stream.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            if raw.len().saturating_add(n) > MAX_RESPONSE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "远端响应超过 48 MB 限制",
                ));
            }
            raw.extend_from_slice(&buf[..n]);
        }
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| "读取远端响应超时".to_string())?;
    read_result.map_err(|error| format!("读取远端响应失败：{error}"))?;

    parse_http_response(&raw)
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "远端返回了无效的 HTTP 响应".to_string())?;
    let head =
        std::str::from_utf8(&raw[..split]).map_err(|_| "远端 HTTP 响应头编码无效".to_string())?;
    let mut lines = head.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| "远端 HTTP 状态行缺失".to_string())?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| "远端 HTTP 状态码无效".to_string())?;
    let mut chunked = false;
    for line in lines {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }
    let body_raw = &raw[split + 4..];
    let body = if chunked {
        decode_chunked(body_raw)?
    } else {
        body_raw.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < input.len() {
        let Some(crlf) = input[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err("远端分块响应格式无效".into());
        };
        let size_line = std::str::from_utf8(&input[pos..pos + crlf])
            .map_err(|_| "远端分块大小无效".to_string())?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size =
            usize::from_str_radix(size_hex, 16).map_err(|_| "远端分块大小解析失败".to_string())?;
        pos += crlf + 2;
        if size == 0 {
            break;
        }
        if pos.saturating_add(size) > input.len() {
            return Err("远端分块响应被截断".into());
        }
        out.extend_from_slice(&input[pos..pos + size]);
        pos += size;
        if input.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Ok(out)
}

fn url_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

/// 探测单台局域网设备的连通性、鉴权和年度同步接口可用性。
pub async fn probe_peer(
    host: &str,
    port: u16,
    token: &str,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> LanPeerProbeResult {
    let peer = StoredLanPeer {
        id: String::new(),
        name: String::new(),
        host: host.into(),
        port,
        token: token.into(),
        enabled: true,
    };
    match read_snapshot(&peer, start, end, None, true).await {
        Ok((name, count, _)) => LanPeerProbeResult {
            ok: true,
            server_name: Some(name),
            event_count: Some(count),
            message: format!("连接成功，已读取 {count} 条年度记录"),
        },
        Err((_, message)) => LanPeerProbeResult {
            ok: false,
            server_name: None,
            event_count: None,
            message,
        },
    }
}

// 兼容只识别 start/end 的旧服务端，限制每段 28 天。新版以 rangeEnd 指明
// 整个查询区间，使用稳定游标分页。全部分页通过校验后才能替换上次完整快照。
type FetchError = (&'static str, String);
const CHANGED: &str = "同步期间账本发生变化";
async fn read_snapshot(
    peer: &StoredLanPeer,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    cached: Option<&CachedPeerYear>,
    probe: bool,
) -> Result<(String, u64, Option<CachedPeerYear>), FetchError> {
    use LanUsageEventsResponse::*;
    let mut begin = start;
    let base = cached.filter(|c| !c.legacy);
    let mut generation = base.map(|c| c.generation.clone()).unwrap_or_default();
    let mut cursor = base.map_or(0, |c| c.through);
    let mut through = cursor;
    let mut legacy = false;
    let mut prior_revision = None;
    let mut events = PeerPages::default();
    let mut old_pages = None;
    let mut count = 0;
    let mut fingerprint = String::new();
    let mut segment = chrono::TimeDelta::days(28);
    for _ in 0..1024 {
        let stop = (begin + segment).min(end);
        let mut query = format!(
            "/usage-events?start={}&end={}&rangeEnd={}&cursor={cursor}&countOnly={probe}",
            url_encode_component(&begin.to_rfc3339()),
            url_encode_component(&stop.to_rfc3339()),
            url_encode_component(&end.to_rfc3339())
        );
        if !generation.is_empty() {
            query.push_str("&base=");
            query.push_str(&url_encode_component(&generation));
        }
        let reusable = cached.filter(|v| !v.legacy && prior_revision.is_none());
        if let Some(item) = reusable {
            query.push_str("&knownRevision=");
            query.push_str(&url_encode_component(&item.revision));
        }
        let body = match http_get_json(&peer.host, peer.port, &query, Some(&peer.token)).await {
            Ok((200, body)) => body,
            Ok((403, _)) => return Err(("auth", "配对令牌无效".into())),
            Ok((404 | 503, _)) => {
                return Err(("error", "远端 QuotaNest 需升级以支持跨设备年度汇总".into()));
            }
            Ok((status, _)) => return Err(("error", format!("远端返回 HTTP {status}"))),
            Err(e) if e.contains("48 MB") && segment.num_seconds() > 1 && cursor == 0 => {
                segment = segment / 2;
                continue;
            }
            Err(e) => return Err(("offline", e)),
        };
        let response = serde_json::from_slice(&body)
            .map_err(|_| ("error", "远端返回的数据格式无效".into()))?;
        let (name, rev, min_at_us, max_at_us, batch, next) = match response {
            Retry => return Err(("error", CHANGED.into())),
            Count {
                server_name,
                event_count,
            } if probe => return Ok((server_name, event_count, None)),
            Unchanged {
                server_name,
                revision,
                ..
            } if reusable.is_some_and(|item| item.revision == revision) => {
                return Ok((server_name, 0, cached.cloned()));
            }
            Page {
                server_name,
                revision,
                min_at_us,
                max_at_us,
                events,
                next_cursor,
                generation: received,
                through: last,
            } if !legacy && !probe => {
                if received != generation {
                    if prior_revision.is_some() {
                        return Err(("error", CHANGED.into()));
                    }
                    cursor = 0;
                    generation = received;
                } else if prior_revision.is_none()
                    && let Some(previous) = base
                {
                    old_pages = Some(previous.events.clone());
                }
                if last < cursor
                    || (!events.is_empty() && last == cursor)
                    || next_cursor.is_some_and(|n| n != last)
                {
                    return Err(("error", "增量游标无效".into()));
                }
                through = last;
                (
                    server_name,
                    revision,
                    min_at_us,
                    max_at_us,
                    events,
                    next_cursor,
                )
            }
            Changed {
                server_name,
                revision,
                min_at_us,
                max_at_us,
                events,
                ..
            } if prior_revision.is_none() || legacy => {
                legacy = true;
                fingerprint.push_str(&hash_usage_token(
                    std::str::from_utf8(&body).map_err(|_| ("error", "编码异常".into()))?,
                ));
                (server_name, revision, min_at_us, max_at_us, events, None)
            }
            _ => return Err(("error", "同步协议响应与请求不匹配".into())),
        };
        if prior_revision.as_ref().is_some_and(|old| old != &rev) {
            return Err(("error", CHANGED.into()));
        }
        prior_revision = Some(rev.clone());
        let upper = if legacy { stop } else { end };
        if batch
            .iter()
            .any(|e| e.t < begin.timestamp_micros() || e.t >= upper.timestamp_micros())
            || next.is_some_and(|n| n <= cursor || batch.is_empty())
        {
            return Err(("error", "分页游标或时间范围无效".into()));
        }
        count += batch.len() as u64;
        if let Some(previous) = old_pages.take() {
            events = previous;
        }
        if !probe && !batch.is_empty() {
            events.pages.push(Arc::new(batch));
        }
        if let Some(n) = next {
            cursor = n;
            continue;
        }
        if legacy && stop < end {
            begin = stop;
            continue;
        }
        let snapshot = (!probe).then(|| CachedPeerYear {
            revision: if legacy {
                hash_usage_token(&fingerprint)
            } else {
                rev
            },
            legacy,
            min_at_us,
            max_at_us,
            events,
            generation,
            through,
        });
        return Ok((name, count, snapshot));
    }
    Err(("error", "年度记录分页数过多".into()))
}

/// 单台远端设备在年度拉取中的结果（含事件、时间边界、修订号与状态）。
pub struct PeerAnnualFetch {
    pub status: AnnualPeerStatus,
    pub revision_part: String,
    pub bounds: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub events: PeerPages,
}

/// 拉取单台已启用局域网设备的脱敏年度事件；优先复用修订号缓存，离线时优雅降级。
pub async fn fetch_peer_annual(
    peer: StoredLanPeer,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> PeerAnnualFetch {
    let identity = hash_usage_token(&format!(
        "{:?}",
        (&peer.host, peer.port, &peer.token, &peer.name)
    ));
    let cache_key = (
        peer.id.clone(),
        identity.clone(),
        start.timestamp_micros(),
        end.timestamp_micros(),
    );
    let cached = peer_cache()
        .lock()
        .ok()
        .and_then(|map| map.get(&cache_key).cloned());
    let mut result = read_snapshot(&peer, start, end, cached.as_ref(), false).await;
    if matches!(&result,Err((_,message)) if message==CHANGED) {
        result = read_snapshot(&peer, start, end, None, false).await;
    }
    let mut fetched = match result {
        Ok((_, _, Some(item))) => {
            if let Ok(mut map) = peer_cache().lock() {
                map.insert(cache_key, item.clone());
            }
            peer_result(peer, Some(item), "online", None)
        }
        Err(("auth", e)) => {
            if let Ok(mut map) = peer_cache().lock() {
                map.remove(&cache_key);
            }
            peer_result(peer, None, "error", Some(e))
        }
        Err((kind, e)) => peer_result(peer, cached, kind, Some(e)),
        _ => peer_result(peer, cached, "error", Some("年度记录缺失".into())),
    };
    fetched.revision_part = hash_usage_token(&format!(
        "{}:{identity}:{:?}",
        fetched.revision_part, fetched.status.error
    ));
    fetched
}

fn peer_result(
    peer: StoredLanPeer,
    cached: Option<CachedPeerYear>,
    kind: &str,
    error: Option<String>,
) -> PeerAnnualFetch {
    let status = if cached.is_some() && error.is_some() {
        "cached"
    } else {
        kind
    };
    if let Some(item) = cached {
        let bounds = item.min_at_us.zip(item.max_at_us).and_then(|(lo, hi)| {
            DateTime::from_timestamp_micros(lo).zip(DateTime::from_timestamp_micros(hi))
        });
        return PeerAnnualFetch {
            status: AnnualPeerStatus {
                id: peer.id.clone(),
                name: peer.name,
                host: peer.host,
                port: peer.port,
                status: status.into(),
                event_count: item.events.len() as u64,
                error: error.map(|e| format!("已回退使用缓存（{e}）")),
            },
            revision_part: format!("{}:{status}:{}", peer.id, item.revision),
            bounds,
            events: item.events,
        };
    }
    PeerAnnualFetch {
        status: AnnualPeerStatus {
            id: peer.id.clone(),
            name: peer.name,
            host: peer.host,
            port: peer.port,
            status: kind.into(),
            event_count: 0,
            error,
        },
        revision_part: format!("{}:{kind}", peer.id),
        bounds: None,
        events: PeerPages::default(),
    }
}
