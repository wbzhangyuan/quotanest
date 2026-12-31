//! 把路径、环境变量、文件系统、进程运行器拼成 core 的 [`Platform`] 端口。
//!
//! 「当前跑在哪个操作系统上」的判断只在 [`PathFlavor::host`]、[`LaunchStyle::host`]、
//! [`TerminationPolicy::host`] 这三处，别处一律拿它们的返回值。

use std::collections::BTreeMap;

use quotanest_core::ports::{
    Platform, PlatformFileSystem, PlatformPaths, PortResult, ProcessRunner,
};

use super::child_process::{IoProcessRunner, LaunchStyle, TerminationPolicy};
use super::file_system::IoFileSystem;
use super::paths::{HostPaths, PathFlavor};

/// core [`Platform`] 端口的真实实现。
///
/// 构造时收一张环境变量表，之后不再读环境：core 只经 [`Platform::environment`] 看环境，
/// 测试注入一张假表就能让结果不随运行测试的机器而变。
pub struct HostPlatform {
    paths: HostPaths,
    environment: BTreeMap<String, String>,
    fs: IoFileSystem,
    processes: IoProcessRunner,
}

impl HostPlatform {
    /// 按 `flavor` 那一套约定装配。
    ///
    /// 三套约定都能在任何机器上构造出来，测试因此能在 macOS 上验 Windows 的那一套；
    /// 装配生产用的那个走 [`HostPlatform::host`]。
    pub fn new(flavor: PathFlavor, mut environment: BTreeMap<String, String>) -> PortResult<Self> {
        let (style, termination) = match flavor {
            PathFlavor::Windows => (LaunchStyle::Windows, TerminationPolicy::ForceOnly),
            _ => (
                LaunchStyle::Posix,
                TerminationPolicy::GracefulThenForce {
                    grace: std::time::Duration::from_secs(2),
                },
            ),
        };
        let paths = HostPaths::new(flavor, &environment)?;
        // 定位到 CLI 后，它的 shebang 仍经 PATH 查解释器；同步补充目录才能启动脚本。
        environment.insert("PATH".to_string(), paths.subprocess_path());
        Ok(Self {
            paths,
            environment,
            fs: IoFileSystem::new(),
            processes: IoProcessRunner::new(style, termination),
        })
    }

    /// 按当前操作系统装配。
    ///
    /// `environment` 给 `None` 时取进程自己的环境变量；显式传入主要给测试用。
    /// 除 macOS / Windows 外的类 Unix 系统（Linux、BSD 等）一律当作 Linux 处理，
    /// 因为它们的路径与安装惯例相同。
    pub fn host(environment: Option<BTreeMap<String, String>>) -> PortResult<Self> {
        Self::new(
            PathFlavor::host(),
            environment.unwrap_or_else(process_environment),
        )
    }

    /// 这台机器（或这次构造选的）是哪一套约定。
    pub const fn flavor(&self) -> PathFlavor {
        self.paths.flavor()
    }
}

/// 进程自己的环境变量。**整个仓库里唯一一处 `std::env::vars`**：core 不读环境，
/// 只经 [`Platform::environment`] 看。
///
/// 键序用 `BTreeMap` 的字典序而不是系统给的顺序：报告与存储要逐字可比，
/// 排序一次省得两版对拍时被 `environ` 的顺序差异带跑。
pub fn process_environment() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

impl Platform for HostPlatform {
    fn paths(&self) -> &dyn PlatformPaths {
        &self.paths
    }

    fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    fn fs(&self) -> &dyn PlatformFileSystem {
        &self.fs
    }

    fn processes(&self) -> &dyn ProcessRunner {
        &self.processes
    }
}

/// 本机主机名。
///
/// 放在平台层而不是 CLI 里：`cfg` 判断只准出现在这一层。
/// 但它**不进 core 的 [`Platform`] 端口**——core 不需要知道主机名，
/// 那个端口是给采集用的，塞进去等于用展示层的关注点污染它。
/// 主客户端默认名（`--name` 不给时）用它。
#[cfg(unix)]
pub fn host_name() -> String {
    // 走 gethostname(2)：这是用户在别处看到的那个机器名。
    let mut buffer = vec![0u8; 256];
    // SAFETY: 缓冲区是自己持有的，长度如实传给内核；失败时不读里面的内容。
    let code = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) };
    if code != 0 {
        return "localhost".to_string();
    }
    let end = buffer
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

/// Windows 上取 `%COMPUTERNAME%`。
#[cfg(not(unix))]
pub fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "localhost".to_string())
}

/// Ctrl-C 的订阅。**构造即注册**：POSIX 的处理器在 `signal()` 里就装上了，
/// 装配期间来的信号会排队等 `recv()`，不会落到默认动作（直接打死进程）上。
#[cfg(unix)]
pub fn interrupt() -> std::io::Result<tokio::signal::unix::Signal> {
    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
}

/// Windows 上没有 SIGINT，Ctrl-C 走控制台事件；同样是构造即注册。
#[cfg(not(unix))]
pub fn interrupt() -> std::io::Result<tokio::signal::windows::CtrlC> {
    tokio::signal::windows::ctrl_c()
}
