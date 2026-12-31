//! UDP 发现信标。
//!
//! 信标本身（编解码、键序、`type` 与 `protocolVersion` 两个常量键）已经由
//! `quotanest_protocol::messages::Beacon` 实现，这里只负责「往哪儿发、隔多久发一次」。

use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Mutex;
use std::time::Duration;

use quotanest_core::ports::{PortError, PortResult};
use quotanest_protocol::messages::{Beacon, Protocol};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;

/// 每隔 [`DiscoveryBeacon::interval`] 向 [`DiscoveryBeacon::target`] 发一次 [`Beacon`]（缺省是受限广播），让同网络的客户端
/// 不用手动输入地址就能发现主客户端。发现是尽力而为：客户端始终可以直接用 host:port 连接。
///
/// 实现是一个后台任务循环 `sleep`，[`DiscoveryBeacon::stop`] 把它 abort 掉，
/// 套接字随任务一起被 drop。
pub struct DiscoveryBeacon {
    /// 要广播出去的信标内容。
    beacon: Beacon,
    /// 广播间隔。
    interval: Duration,
    /// 信标发往的地址，端口恒为 [`Protocol::DISCOVERY_PORT`]。生产是 [`Ipv4Addr::BROADCAST`]；
    /// 测试发往回环，不依赖宿主能不能发受限广播。
    target: Ipv4Addr,
    /// 正在跑的广播任务；未启动（或已停止）时为 `None`。
    task: Mutex<Option<JoinHandle<()>>>,
}

impl DiscoveryBeacon {
    /// 默认广播间隔。
    pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(3);

    /// 自定义广播间隔与目标地址，只为测试与特殊网络留出余地。
    pub fn with_interval(beacon: Beacon, interval: Duration, target: Ipv4Addr) -> Self {
        Self {
            beacon,
            interval,
            target,
            task: Mutex::new(None),
        }
    }

    /// 绑定一个随机 UDP 端口、开启广播权限，立即发一次并按 `interval` 周期重复。
    ///
    /// 重复调用会先把上一轮停掉，不会留下两个任务对着同一份信标广播。
    pub async fn start(&self) -> PortResult<()> {
        self.stop();

        // 绑 0 端口：信标是单向的，不需要固定的源端口，内核随便给一个就行。
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .await
            .map_err(|_| PortError::new("BeaconBindFailed"))?;
        socket
            .set_broadcast(true)
            .map_err(|_| PortError::new("BeaconBroadcastDenied"))?;

        let payload = self.beacon.encode().into_bytes();
        let target = SocketAddrV4::new(self.target, Protocol::DISCOVERY_PORT);
        // 第一发在 start 里做掉：调用方 await 返回之后，网络上已经有一份信标了，
        // 不必等第一个间隔过去。
        let _ = socket.send_to(&payload, target).await;

        let interval = self.interval;
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                // 发失败（没网卡、网段不允许广播）不是错误，下个周期再试——
                // 发现本来就是尽力而为的。
                let _ = socket.send_to(&payload, target).await;
            }
        });
        *self.task.lock().expect("信标任务锁不跨 await，不会中毒") = Some(task);
        Ok(())
    }

    /// 停止周期广播并释放 UDP 套接字。重复调用不出错。
    pub fn stop(&self) {
        if let Some(task) = self
            .task
            .lock()
            .expect("信标任务锁不跨 await，不会中毒")
            .take()
        {
            // 任务被 abort 之后，它捕获的 UdpSocket 随之 drop，端口就释放了。
            task.abort();
        }
    }
}

impl Drop for DiscoveryBeacon {
    fn drop(&mut self) {
        self.stop();
    }
}

/// 客户端可以连接的、非回环的 IPv4 地址列表，用于启动横幅展示。
///
/// 枚举网卡，去掉回环地址。`if-addrs` 是一次同步系统调用，不套 async。
/// 枚举失败（罕见）返回空列表，调用方自己退回 `127.0.0.1`——启动横幅不该因为
/// 读不到网卡就让守护进程起不来。
pub fn lan_addresses() -> Vec<String> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    interfaces
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr.ip() {
            std::net::IpAddr::V4(v4) => Some(v4.to_string()),
            std::net::IpAddr::V6(_) => None,
        })
        .collect()
}
