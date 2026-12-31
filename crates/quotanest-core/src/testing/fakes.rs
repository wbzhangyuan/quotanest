//! 端口的假实现：假平台、脚本化子进程、内存 Store、记录型出口、假 adapter。
//!
//! **这里没有假时钟**：虚拟时间由 `#[tokio::test(start_paused = true)]` 提供，
//! 时钟本身用 [`crate::testing::TokioClock`]，不需要手动推进，
//! 也就不需要任何「放行 N 轮」的魔数。
//!
//! 三条贯穿本模块的形状约定：
//!
//! - **要多个可选项就用 builder**，例如 [`FakePlatform::builder`]。
//! - **可变状态走内部可变性加访问器**：端口的写方法都取 `&self`（句柄要能被
//!   两条线共享），所以改「现在」是 [`FakePlatform::set_now`]，
//!   读参数是 [`ScriptedProcess::arguments`]。
//! - **失败一律是 `Err(PortError)`**，摘要只到类型名级别，不带路径。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use quotanest_protocol::messages::HudEvent;
use quotanest_protocol::models::{TokenBucket, TokenDelta, UsageReport};
use tokio::sync::{broadcast, mpsc, watch};

use crate::domain::{
    AgentInfo, Evidence, Installation, QuotaError, QuotaReading, QuotaSample, UsageEvent,
};
use crate::ports::{
    ActivityBatch, ActivityCapability, AgentAdapter, FileInfo, OffsetLookup, Outlet, OutletContext,
    OutletStatus, Platform, PlatformFileSystem, PlatformPaths, PortError, PortResult,
    ProcessRunner, QuotaCapability, ReadOffset, RunningProcess, Store,
};

/// 假实现的默认虚拟时刻。
fn default_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .single()
        .expect("2026-01-01T00:00:00Z 是合法时刻")
}

// ============================================================== FakePlatform

/// 造一个 [`ScriptedProcess`] 的工厂：拿到调用方传的参数，决定这次启动出什么进程。
///
/// 拿到本次启动的参数，据此决定造哪一个进程。
pub type ScriptFactory = Arc<dyn Fn(&[String]) -> Arc<ScriptedProcess> + Send + Sync>;

/// 一个还开着的 `watch()` 订阅。
struct Watch {
    /// 被盯的目录。
    directory: String,
    /// 变化的发送端；把它丢掉就等于关掉这条流。
    sender: mpsc::Sender<String>,
}

/// [`FakePlatform`] 里所有会变的东西。路径与环境变量不在这里：
/// [`PlatformPaths`] 的访问器返回借用，藏在锁后面就借不出来了，而它们本来也不变。
struct FakePlatformState {
    /// 固定时钟：写入的文件与构造时给的文件都用它当 mtime。
    now: DateTime<Utc>,
    /// 路径 → 文件内容。
    files: BTreeMap<String, String>,
    directories: BTreeSet<String>,
    mtimes: BTreeMap<String, DateTime<Utc>>,
    /// 路径 → 文件身份。没登记的文件 `stat` 出来身份为 `None`。
    identities: BTreeMap<String, u64>,
    /// `read_bytes` 累计交出去的字节数，给「续读没有从 0 读」这类断言用。
    bytes_read: u64,
    watches: Vec<Watch>,
    /// 非空时 `watch()` 一律失败，用来验证「盯不上目录不致命，兜底定时器照样读」。
    watch_error: Option<PortError>,
    /// 可执行文件 → 启动它时该造出哪个进程。两次调用之间随便改，
    /// 下一次 `start` 就走新的脚本。
    scripts: BTreeMap<String, ScriptFactory>,
    /// 这个平台启动过的每个进程，按顺序。
    started: Vec<Arc<ScriptedProcess>>,
}

/// 内存版 [`Platform`]。它自己同时实现 [`PlatformFileSystem`]、[`PlatformPaths`] 与
/// [`ProcessRunner`]，所以 `platform.fs()`、`platform.paths()`、`platform.processes()`
/// 都直接返回 `self`。
pub struct FakePlatform {
    home: String,
    app_data: String,
    environment: BTreeMap<String, String>,
    application_directories: Vec<String>,
    executable_search_path: Vec<String>,
    executable_extensions: Vec<String>,
    state: Mutex<FakePlatformState>,
}

impl Default for FakePlatform {
    fn default() -> Self {
        Self::builder().build()
    }
}

impl FakePlatform {
    /// 全默认的假平台：空文件系统、空环境、没有脚本。
    pub fn new() -> Self {
        Self::default()
    }

    /// 需要预置文件、目录、脚本时从这里起手。
    pub fn builder() -> FakePlatformBuilder {
        FakePlatformBuilder::default()
    }

    /// 当前的固定时刻。
    pub fn now(&self) -> DateTime<Utc> {
        self.state.lock().expect("假平台的锁不会中毒").now
    }

    /// 改固定时刻。两次调用之间改它，再用 [`FakePlatform::set_modified`] 把某个文件的
    /// 时间往回调，就能驱动依赖时间的测试。
    pub fn set_now(&self, now: DateTime<Utc>) {
        self.state.lock().expect("假平台的锁不会中毒").now = now;
    }

    /// 测试钩子：不经过 `write_as_string` 直接设定 `path` 的 mtime（一般是往回调）。
    pub fn set_modified(&self, path: &str, at: DateTime<Utc>) {
        self.state
            .lock()
            .expect("假平台的锁不会中毒")
            .mtimes
            .insert(path.to_string(), at);
    }

    /// 测试钩子：给 `path` 登记一个文件身份，之后 `stat` 带上它。
    pub fn set_identity(&self, path: &str, identity: u64) {
        self.state
            .lock()
            .expect("假平台的锁不会中毒")
            .identities
            .insert(path.to_string(), identity);
    }

    /// 测试钩子：同一路径换成一个新文件——内容、身份都换，mtime 取当前时刻。
    pub fn replace_file(&self, path: &str, contents: &str, identity: u64) {
        let mut state = self.state.lock().expect("假平台的锁不会中毒");
        let now = state.now;
        state.files.insert(path.to_string(), contents.to_string());
        state.mtimes.insert(path.to_string(), now);
        state.identities.insert(path.to_string(), identity);
    }

    /// `read_bytes` 至今累计交出去的字节数。
    pub fn bytes_read(&self) -> u64 {
        self.state.lock().expect("假平台的锁不会中毒").bytes_read
    }

    /// 这个平台启动过的每个进程，按顺序。
    pub fn started(&self) -> Vec<Arc<ScriptedProcess>> {
        self.state
            .lock()
            .expect("假平台的锁不会中毒")
            .started
            .clone()
    }

    /// 测试钩子：让接下来的 `watch()` 一律失败（`None` 恢复正常）。
    ///
    /// 端口把「订阅建立不起来」表达成 `Err`，而 Scheduler 有一条「盯不上也不致命、
    /// 兜底定时器照样会读」的退路——要验证那条退路就得能让 `watch` 失败。
    pub fn set_watch_error(&self, error: Option<PortError>) {
        self.state.lock().expect("假平台的锁不会中毒").watch_error = error;
    }

    /// 关掉所有还开着的 `watch()` 流并忘掉它们。用过 `watch` 的测试在结尾调一次。
    ///
    /// Rust 里「关流」就是把发送端丢掉，接收端随即收到 `None`。没有监听时再调一次
    /// 是空操作。
    pub fn close(&self) {
        self.state
            .lock()
            .expect("假平台的锁不会中毒")
            .watches
            .clear();
    }

    /// 测试钩子：假装 `path` 变了。通知每个目录是它前缀的 `watch()`。
    ///
    /// 通道满了就丢：调用方只把每条消息当作「有变化」的信号，去抖是调用方的责任。
    pub fn emit_change(&self, path: &str) {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        for watch in &state.watches {
            let prefix = if watch.directory.ends_with('/') {
                watch.directory.clone()
            } else {
                format!("{}/", watch.directory)
            };
            if path.starts_with(&prefix) {
                let _ = watch.sender.try_send(path.to_string());
            }
        }
    }

    /// `path` 的父目录：没有分隔符、或分隔符就在开头时，父目录是根。
    fn dirname(path: &str) -> String {
        match path.rfind('/') {
            Some(0) | None => "/".to_string(),
            Some(index) => path[..index].to_string(),
        }
    }

    /// `dir` 及其所有祖先目录（含根）。这样登记一个很深的路径，它上面的每层目录
    /// 也都 `exists`。
    fn ancestor_dirs(dir: &str) -> BTreeSet<String> {
        let mut result = BTreeSet::new();
        let mut current = dir.to_string();
        loop {
            result.insert(current.clone());
            if current == "/" {
                break;
            }
            let parent = Self::dirname(&current);
            if parent == current {
                break;
            }
            current = parent;
        }
        result
    }
}

/// [`FakePlatform`] 的构造器。
pub struct FakePlatformBuilder {
    home: String,
    app_data: String,
    environment: BTreeMap<String, String>,
    files: BTreeMap<String, String>,
    directories: BTreeSet<String>,
    application_directories: Vec<String>,
    executable_search_path: Vec<String>,
    executable_extensions: Vec<String>,
    scripts: BTreeMap<String, ScriptFactory>,
    now: DateTime<Utc>,
}

impl Default for FakePlatformBuilder {
    fn default() -> Self {
        Self {
            home: "/home/test".to_string(),
            app_data: "/home/test/.quotanest".to_string(),
            environment: BTreeMap::new(),
            files: BTreeMap::new(),
            directories: BTreeSet::new(),
            application_directories: Vec::new(),
            executable_search_path: Vec::new(),
            // POSIX 的默认：空串表示原名。
            executable_extensions: vec![String::new()],
            scripts: BTreeMap::new(),
            now: default_now(),
        }
    }
}

impl FakePlatformBuilder {
    pub fn home(mut self, home: impl Into<String>) -> Self {
        self.home = home.into();
        self
    }

    pub fn app_data(mut self, app_data: impl Into<String>) -> Self {
        self.app_data = app_data.into();
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.environment.insert(key.into(), value.into());
        self
    }

    /// 登记一个文件，顺带把它的父目录都登记成存在。
    pub fn file(mut self, path: impl Into<String>, contents: impl Into<String>) -> Self {
        self.files.insert(path.into(), contents.into());
        self
    }

    pub fn files<K: Into<String>, V: Into<String>>(
        mut self,
        files: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        self.files
            .extend(files.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// 登记一个空目录（连同它的祖先）。
    pub fn directory(mut self, path: impl Into<String>) -> Self {
        self.directories.insert(path.into());
        self
    }

    pub fn directories<S: Into<String>>(mut self, dirs: impl IntoIterator<Item = S>) -> Self {
        self.directories.extend(dirs.into_iter().map(Into::into));
        self
    }

    pub fn application_directories<S: Into<String>>(
        mut self,
        dirs: impl IntoIterator<Item = S>,
    ) -> Self {
        self.application_directories = dirs.into_iter().map(Into::into).collect();
        self
    }

    pub fn executable_search_path<S: Into<String>>(
        mut self,
        path: impl IntoIterator<Item = S>,
    ) -> Self {
        self.executable_search_path = path.into_iter().map(Into::into).collect();
        self
    }

    pub fn executable_extensions<S: Into<String>>(
        mut self,
        extensions: impl IntoIterator<Item = S>,
    ) -> Self {
        self.executable_extensions = extensions.into_iter().map(Into::into).collect();
        self
    }

    /// 给某个可执行文件挂一个脚本工厂。
    pub fn script(mut self, executable: impl Into<String>, factory: ScriptFactory) -> Self {
        self.scripts.insert(executable.into(), factory);
        self
    }

    /// 给某个可执行文件挂一个「不管参数是什么都返回这个进程」的脚本。
    pub fn fixed_script(
        self,
        executable: impl Into<String>,
        process: Arc<ScriptedProcess>,
    ) -> Self {
        self.script(executable, Arc::new(move |_: &[String]| process.clone()))
    }

    /// 虚拟时刻的起点。
    pub fn now(mut self, now: DateTime<Utc>) -> Self {
        self.now = now;
        self
    }

    pub fn build(self) -> FakePlatform {
        let mut directories = self.directories;
        // 构造时给的文件与目录，把它们的祖先目录都登记成存在。
        for path in self.files.keys() {
            directories.extend(FakePlatform::ancestor_dirs(&FakePlatform::dirname(path)));
        }
        for dir in directories.clone() {
            directories.extend(FakePlatform::ancestor_dirs(&dir));
        }
        // 构造时给的文件一律盖上起点时刻的 mtime。
        let mtimes = self
            .files
            .keys()
            .map(|path| (path.clone(), self.now))
            .collect();

        FakePlatform {
            home: self.home,
            app_data: self.app_data,
            environment: self.environment,
            application_directories: self.application_directories,
            executable_search_path: self.executable_search_path,
            executable_extensions: self.executable_extensions,
            state: Mutex::new(FakePlatformState {
                now: self.now,
                files: self.files,
                directories,
                mtimes,
                identities: BTreeMap::new(),
                bytes_read: 0,
                watches: Vec::new(),
                watch_error: None,
                scripts: self.scripts,
                started: Vec::new(),
            }),
        }
    }
}

impl Platform for FakePlatform {
    fn paths(&self) -> &dyn PlatformPaths {
        self
    }

    fn environment(&self) -> &BTreeMap<String, String> {
        &self.environment
    }

    fn fs(&self) -> &dyn PlatformFileSystem {
        self
    }

    fn processes(&self) -> &dyn ProcessRunner {
        self
    }
}

impl PlatformPaths for FakePlatform {
    fn home(&self) -> &str {
        &self.home
    }

    fn app_data(&self) -> &str {
        &self.app_data
    }

    fn application_directories(&self) -> &[String] {
        &self.application_directories
    }

    fn executable_search_path(&self) -> &[String] {
        &self.executable_search_path
    }

    fn executable_extensions(&self) -> &[String] {
        &self.executable_extensions
    }

    fn join(&self, segments: &[&str]) -> String {
        segments.join("/")
    }
}

#[async_trait]
impl PlatformFileSystem for FakePlatform {
    async fn exists(&self, path: &str) -> bool {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        state.files.contains_key(path) || state.directories.contains(path)
    }

    async fn stat(&self, path: &str) -> Option<FileInfo> {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        let modified = state.mtimes.get(path).copied().unwrap_or(state.now);
        let identity = state.identities.get(path).copied();
        if let Some(content) = state.files.get(path) {
            // 大小按 UTF-8 字节算，与真实文件系统一致。
            return Some(FileInfo::new(
                content.len() as u64,
                modified,
                false,
                identity,
            ));
        }
        if state.directories.contains(path) {
            return Some(FileInfo::new(0, modified, true, identity));
        }
        None
    }

    async fn read_as_string(&self, path: &str) -> PortResult<String> {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        state
            .files
            .get(path)
            .cloned()
            .ok_or(PortError::new("NoSuchFile"))
    }

    async fn read_bytes(&self, path: &str, start: u64) -> PortResult<Vec<u8>> {
        let mut state = self.state.lock().expect("假平台的锁不会中毒");
        let content = state
            .files
            .get(path)
            .ok_or(PortError::new("NoSuchFile"))?
            .as_bytes();
        // 起点超过文件末尾时返回空，不越界 panic。
        let start = (start as usize).min(content.len());
        let bytes = content[start..].to_vec();
        state.bytes_read += bytes.len() as u64;
        Ok(bytes)
    }

    async fn list(&self, directory: &str, recursive: bool) -> PortResult<Vec<String>> {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        if !state.directories.contains(directory) {
            return Err(PortError::new("NoSuchDirectory"));
        }
        // 前缀带上分隔符，`/a/bc` 才不会被当成 `/a/b` 的孩子。
        let prefix = if directory.ends_with('/') {
            directory.to_string()
        } else {
            format!("{directory}/")
        };
        Ok(state
            .files
            .keys()
            .filter(|path| {
                let Some(rest) = path.strip_prefix(&prefix) else {
                    return false;
                };
                recursive || !rest.contains('/')
            })
            .cloned()
            .collect())
    }

    async fn list_directories(&self, directory: &str) -> PortResult<Vec<String>> {
        let state = self.state.lock().expect("假平台的锁不会中毒");
        if !state.directories.contains(directory) {
            return Err(PortError::new("NoSuchDirectory"));
        }
        let prefix = if directory.ends_with('/') {
            directory.to_string()
        } else {
            format!("{directory}/")
        };
        Ok(state
            .directories
            .iter()
            .filter(|path| {
                let Some(rest) = path.strip_prefix(&prefix) else {
                    return false;
                };
                !rest.is_empty() && !rest.contains('/')
            })
            .cloned()
            .collect())
    }

    async fn write_as_string(&self, path: &str, contents: &str) -> PortResult<()> {
        let mut state = self.state.lock().expect("假平台的锁不会中毒");
        let now = state.now;
        state.files.insert(path.to_string(), contents.to_string());
        state.mtimes.insert(path.to_string(), now);
        let ancestors = FakePlatform::ancestor_dirs(&FakePlatform::dirname(path));
        state.directories.extend(ancestors);
        Ok(())
    }

    fn watch(&self, directory: &str) -> PortResult<mpsc::Receiver<String>> {
        let mut state = self.state.lock().expect("假平台的锁不会中毒");
        if let Some(error) = state.watch_error {
            return Err(error);
        }
        let (sender, receiver) = mpsc::channel(64);
        state.watches.push(Watch {
            directory: directory.to_string(),
            sender,
        });
        Ok(receiver)
    }
}

#[async_trait]
impl ProcessRunner for FakePlatform {
    async fn start(
        &self,
        executable: &str,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>> {
        let mut state = self.state.lock().expect("假平台的锁不会中毒");
        let factory = state
            .scripts
            .get(executable)
            .cloned()
            .ok_or(PortError::new("NoScriptedExecutable"))?;
        let process = factory(arguments);
        // 回填调用方传了什么，测试据此断言。
        process.record_start(arguments, working_directory, environment);
        state.started.push(process.clone());
        Ok(process)
    }
}

// =========================================================== ScriptedProcess

/// 收到一行标准输入时该往标准输出回哪几行。
///
/// 闭包拿不到进程自身（会绕成循环引用），所以形状是「返回要回的行」，
/// 由 [`ScriptedProcess::write_line`] 代为推送——「收到请求才回一行」的引擎
/// 正是这个形状。要更自由地推，用 [`ScriptedProcess::push_stdout`]。
pub type StdinHandler = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// [`ScriptedProcess`] 里会变的那几项。
struct ScriptedProcessState {
    /// 经 `write_line` 写进来的每一行，按顺序。
    stdin_lines: Vec<String>,
    /// 由 [`FakePlatform`] 的 `start` 回填。
    arguments: Option<Vec<String>>,
    working_directory: Option<String>,
    environment: Option<BTreeMap<String, String>>,
}

/// 完全由测试驱动的 [`RunningProcess`]。
pub struct ScriptedProcess {
    /// 标准输出的发送端；丢掉它就等于「输出结束」，接收端随即收到 `None`。
    stdout_tx: Mutex<Option<mpsc::Sender<String>>>,
    /// 标准输出的接收端，`take_stdout_lines` 只能取走一次。
    stdout_rx: Mutex<Option<mpsc::Receiver<String>>>,
    stderr_tx: Mutex<Option<mpsc::Sender<String>>>,
    stderr_rx: Mutex<Option<mpsc::Receiver<String>>>,
    on_stdin: Option<StdinHandler>,
    /// 退出码；`None` 表示还在跑，`exit_code()` 会一直等。
    exit: watch::Sender<Option<i32>>,
    state: Mutex<ScriptedProcessState>,
}

impl ScriptedProcess {
    /// 三条流都可省：不给就是空输出、永不退出。
    pub fn builder() -> ScriptedProcessBuilder {
        ScriptedProcessBuilder::default()
    }

    /// 空输出、永不退出的进程。
    pub fn new() -> Arc<Self> {
        Self::builder().build()
    }

    /// 经 [`RunningProcess::write_line`] 写进来的每一行，按顺序。
    pub fn stdin_lines(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("脚本进程的锁不会中毒")
            .stdin_lines
            .clone()
    }

    /// 启动时调用方传的参数，由 [`FakePlatform`] 回填；没启动过就是 `None`。
    pub fn arguments(&self) -> Option<Vec<String>> {
        self.state
            .lock()
            .expect("脚本进程的锁不会中毒")
            .arguments
            .clone()
    }

    /// 同 [`ScriptedProcess::arguments`]，由 [`FakePlatform`] 回填。
    pub fn working_directory(&self) -> Option<String> {
        self.state
            .lock()
            .expect("脚本进程的锁不会中毒")
            .working_directory
            .clone()
    }

    /// 同 [`ScriptedProcess::arguments`]，由 [`FakePlatform`] 回填。
    pub fn environment(&self) -> Option<BTreeMap<String, String>> {
        self.state
            .lock()
            .expect("脚本进程的锁不会中毒")
            .environment
            .clone()
    }

    /// 测试钩子：往标准输出推一行。流已经结束（或通道满）时返回 `false`。
    pub fn push_stdout(&self, line: impl Into<String>) -> bool {
        Self::push(&self.stdout_tx, line.into())
    }

    /// 测试钩子：往标准错误推一行。
    pub fn push_stderr(&self, line: impl Into<String>) -> bool {
        Self::push(&self.stderr_tx, line.into())
    }

    /// 测试钩子：标准输出到此为止，接收端随即收到 `None`。
    pub fn close_stdout(&self) {
        *self.stdout_tx.lock().expect("脚本进程的锁不会中毒") = None;
    }

    /// 标准错误到此为止。只在这个假实现内部用：进程退出时两条流一起收尾。
    fn close_stderr(&self) {
        *self.stderr_tx.lock().expect("脚本进程的锁不会中毒") = None;
    }

    /// 测试钩子：让进程以 `code` 退出，并把两条输出流收尾。
    ///
    /// 已经退出过就什么都不做——`kill()` 在自然退出之后不该改写退出码。
    pub fn finish(&self, code: i32) {
        // 用 `send_if_modified` 而不是 `send`：`send` 在没有订阅者时会失败并且**不写值**，
        // 而 `exit_code()` 往往是退出之后才订阅的。判定与写入在这里也是原子的。
        self.exit.send_if_modified(|current| match current {
            Some(_) => false,
            None => {
                *current = Some(code);
                true
            }
        });
        self.close_stdout();
        self.close_stderr();
    }

    fn push(slot: &Mutex<Option<mpsc::Sender<String>>>, line: String) -> bool {
        let sender = slot.lock().expect("脚本进程的锁不会中毒").clone();
        sender.is_some_and(|sender| sender.try_send(line).is_ok())
    }

    /// 由 [`FakePlatform`] 的 `start` 回填启动参数。
    fn record_start(
        &self,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
    ) {
        let mut state = self.state.lock().expect("脚本进程的锁不会中毒");
        state.arguments = Some(arguments.to_vec());
        state.working_directory = working_directory.map(str::to_string);
        state.environment = environment.cloned();
    }
}

/// [`ScriptedProcess`] 的构造器。
#[derive(Default)]
pub struct ScriptedProcessBuilder {
    stdout_lines: Vec<String>,
    stderr_lines: Vec<String>,
    exit_code: Option<i32>,
    on_stdin: Option<StdinHandler>,
}

impl ScriptedProcessBuilder {
    /// 预先排好的标准输出行，`take_stdout_lines` 一订就能读到。
    pub fn stdout_lines<S: Into<String>>(mut self, lines: impl IntoIterator<Item = S>) -> Self {
        self.stdout_lines = lines.into_iter().map(Into::into).collect();
        self
    }

    /// 预先排好的标准错误行。
    pub fn stderr_lines<S: Into<String>>(mut self, lines: impl IntoIterator<Item = S>) -> Self {
        self.stderr_lines = lines.into_iter().map(Into::into).collect();
        self
    }

    /// 造出来就已经退出的进程；不给就是永不退出。
    pub fn exit_code(mut self, code: i32) -> Self {
        self.exit_code = Some(code);
        self
    }

    /// 每次 `write_line` 时调用，返回要往标准输出回的行。
    pub fn on_stdin(mut self, handler: StdinHandler) -> Self {
        self.on_stdin = Some(handler);
        self
    }

    pub fn build(self) -> Arc<ScriptedProcess> {
        let (stdout_tx, stdout_rx) = mpsc::channel(self.stdout_lines.len().max(16));
        for line in self.stdout_lines {
            stdout_tx.try_send(line).expect("通道容量够装预排的输出行");
        }
        let (stderr_tx, stderr_rx) = mpsc::channel(self.stderr_lines.len().max(16));
        for line in self.stderr_lines {
            stderr_tx.try_send(line).expect("通道容量够装预排的错误行");
        }
        let (exit, _) = watch::channel(self.exit_code);

        let process = ScriptedProcess {
            stdout_tx: Mutex::new(Some(stdout_tx)),
            stdout_rx: Mutex::new(Some(stdout_rx)),
            stderr_tx: Mutex::new(Some(stderr_tx)),
            stderr_rx: Mutex::new(Some(stderr_rx)),
            on_stdin: self.on_stdin,
            exit,
            state: Mutex::new(ScriptedProcessState {
                stdin_lines: Vec::new(),
                arguments: None,
                working_directory: None,
                environment: None,
            }),
        };
        // 一造出来就已经退出的进程，两条输出流也就到此为止；已排好的行留在缓冲区里，
        // 接收端照样读得到。
        if self.exit_code.is_some() {
            process.close_stdout();
            process.close_stderr();
        }
        Arc::new(process)
    }
}

#[async_trait]
impl RunningProcess for ScriptedProcess {
    fn take_stdout_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stdout_rx.lock().expect("脚本进程的锁不会中毒").take()
    }

    fn take_stderr_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stderr_rx.lock().expect("脚本进程的锁不会中毒").take()
    }

    fn write_line(&self, line: &str) -> PortResult<()> {
        self.state
            .lock()
            .expect("脚本进程的锁不会中毒")
            .stdin_lines
            .push(line.to_string());
        // 回调是测试给的代码，放开锁再调，免得它回头碰这个进程时自锁。
        if let Some(handler) = &self.on_stdin {
            for reply in handler(line) {
                self.push_stdout(reply);
            }
        }
        Ok(())
    }

    /// 这个假实现不记它被调过：没有用例断言这件事，端口要的只是「幂等且不报错」。
    async fn close_stdin(&self) -> PortResult<()> {
        Ok(())
    }

    async fn exit_code(&self) -> i32 {
        let mut receiver = self.exit.subscribe();
        loop {
            // 借用在语句结束时就还掉，不会跨 await 持有。
            let current = *receiver.borrow_and_update();
            if let Some(code) = current {
                return code;
            }
            if receiver.changed().await.is_err() {
                // 发送端与 `self` 同生共死，`&self` 还在就不可能走到这里。
                return -1;
            }
        }
    }

    async fn kill(&self) -> PortResult<()> {
        // 自然退出过就不改写退出码：先到的那个结果算数。
        self.finish(-1);
        Ok(())
    }
}

// =============================================================== MemoryStore

/// 账本里桶的键：`(15 分钟 UTC 起点, vendor, model)`。
///
/// 故意把起点放在最前面：[`BTreeMap`] 的遍历顺序正好就是端口要求的
/// 「按 start 升序，同 start 内先 vendor 后 model」，查询时不必再排一次。
type BucketKey = (DateTime<Utc>, String, String);

/// [`MemoryStore`] 的全部状态。一把锁罩住，账本的不变量（桶恒等于其事件之和）
/// 才是原子地成立——端口的方法都是同步的，锁里没有 await，不会有死锁。
#[derive(Default)]
struct MemoryStoreState {
    offsets: BTreeMap<String, ReadOffset>,
    samples: Vec<QuotaSample>,
    announced: BTreeSet<String>,
    retained: Option<UsageReport>,
    /// 账本的事件表：`(vendor, key)` → 事件，外加持有它的来源集合。
    /// 来源集合为空的事件不存在。
    events: BTreeMap<(String, String), (UsageEvent, BTreeSet<String>)>,
    /// 由事件派生的桶。四个计数全为 0 的桶直接从表里删掉：
    /// 桶等于其事件之和这件事不受影响。
    buckets: BTreeMap<BucketKey, TokenBucket>,
}

/// 内存版 [`Store`]。
///
/// token 账本按端口的契约实现：事件按 `(vendor, key)` 存、带来源集合，桶只按精确增量改。
/// 不变量「桶恒等于其事件之和」在每次 [`Store::record_usage`] 与
/// [`Store::forget_source`] 之后都成立。
#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<MemoryStoreState>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 测试钩子：账本里现存的全部事件，顺序不保证。
    pub fn usage_events(&self) -> Vec<UsageEvent> {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .events
            .values()
            .map(|(event, _)| event.clone())
            .collect()
    }

    /// 把一条事件加进（`add` 为真）或减出（为假）它所属的桶。
    /// 桶键用 [`TokenBucket::period_start`] 对齐到 15 分钟的 UTC 起点。
    fn apply_to_bucket(
        buckets: &mut BTreeMap<BucketKey, TokenBucket>,
        event: &UsageEvent,
        add: bool,
    ) {
        let start = TokenBucket::period_start(event.at);
        let key = (start, event.vendor.clone(), event.model.clone());
        let bucket = buckets
            .get(&key)
            .cloned()
            .unwrap_or_else(|| TokenBucket::empty(start, &event.vendor, &event.model));
        let delta = TokenDelta {
            input: event.input,
            output: event.output,
            cache_read: event.cache_read,
            cache_write: event.cache_write,
        };
        // 计数是无符号的，所以减法单独写。减掉的一定是之前加过的同一条事件，
        // 减不动就说明「每个桶恒等于其事件之和」这条不变量已经破了，
        // 这里宁可当场炸掉也不悄悄截断。
        let updated = if add {
            bucket.add(delta)
        } else {
            TokenBucket {
                start: bucket.start,
                vendor: bucket.vendor.clone(),
                model: bucket.model.clone(),
                input: bucket
                    .input
                    .checked_sub(delta.input)
                    .expect("桶恒等于其事件之和，减掉的一定是加过的"),
                output: bucket
                    .output
                    .checked_sub(delta.output)
                    .expect("桶恒等于其事件之和，减掉的一定是加过的"),
                cache_read: bucket
                    .cache_read
                    .checked_sub(delta.cache_read)
                    .expect("桶恒等于其事件之和，减掉的一定是加过的"),
                cache_write: bucket
                    .cache_write
                    .checked_sub(delta.cache_write)
                    .expect("桶恒等于其事件之和，减掉的一定是加过的"),
            }
        };
        // 空桶不留在表里：端口允许不返回全 0 的桶，顺手也让长跑的账本不堆垃圾。
        if updated.total() == 0 {
            buckets.remove(&key);
        } else {
            buckets.insert(key, updated);
        }
    }
}

impl Store for MemoryStore {
    fn offset(&self, path: &str) -> Option<ReadOffset> {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .offsets
            .get(path)
            .cloned()
    }

    fn save_offset(&self, path: &str, offset: ReadOffset) {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .offsets
            .insert(path.to_string(), offset);
    }

    fn append_quota_samples(&self, samples: &[QuotaSample]) {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .samples
            .extend_from_slice(samples);
    }

    fn samples(&self, window_id: &str, since: DateTime<Utc>) -> Vec<QuotaSample> {
        let state = self.state.lock().expect("内存 Store 的锁不会中毒");
        let mut matching: Vec<QuotaSample> = state
            .samples
            .iter()
            .filter(|sample| sample.window_id == window_id && sample.observed_at >= since)
            .cloned()
            .collect();
        // 稳定排序：同一刻的采样保持写入顺序，结果才可复现。
        matching.sort_by_key(|sample| sample.observed_at);
        matching
    }

    fn announced(&self) -> BTreeSet<String> {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .announced
            .clone()
    }

    fn mark_announced(&self, key: &str) {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .announced
            .insert(key.to_string());
    }

    fn prune_announced(&self, keep: &BTreeSet<String>) {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .announced
            .retain(|key| keep.contains(key));
    }

    fn retained_report(&self) -> Option<UsageReport> {
        self.state
            .lock()
            .expect("内存 Store 的锁不会中毒")
            .retained
            .clone()
    }

    fn retain(&self, report: &UsageReport) {
        self.state.lock().expect("内存 Store 的锁不会中毒").retained = Some(report.clone());
    }

    fn record_usage(&self, events: &[UsageEvent]) {
        let mut state = self.state.lock().expect("内存 Store 的锁不会中毒");
        let state = &mut *state;
        for event in events {
            let id = (event.vendor.clone(), event.key.clone());
            let Some((existing, sources)) = state.events.get_mut(&id) else {
                Self::apply_to_bucket(&mut state.buckets, event, true);
                let sources = BTreeSet::from([event.source.clone()]);
                state.events.insert(id, (event.clone(), sources));
                continue;
            };
            sources.insert(event.source.clone());
            // `source` 与 `session_id` 只作信息，保留首次读到的（`session_id` 为空是未知，
            // 由后读到的补上）；其余八个字段取四项总和更大的那份，相等留已有的。
            let session_id = existing.session_id.clone().or(event.session_id.clone());
            let updated = if event.total() > existing.total() {
                UsageEvent {
                    source: existing.source.clone(),
                    session_id,
                    ..event.clone()
                }
            } else {
                UsageEvent {
                    session_id,
                    ..existing.clone()
                }
            };
            // 完全相同：同一次响应被重读、从另一个文件读到、或读到的一份总和不更大，
            // 事件与桶都不动。只补了会话 id 时下面的减旧加新净额为零，桶不动。
            if updated == *existing {
                continue;
            }
            // 数值（或时间、模型）变了：先把旧事件从它那个桶里减掉，再把新事件
            // 加进它的桶——旧新未必是同一个桶，所以必须分两步走。
            let previous = std::mem::replace(existing, updated.clone());
            Self::apply_to_bucket(&mut state.buckets, &previous, false);
            Self::apply_to_bucket(&mut state.buckets, &updated, true);
        }
    }

    fn forget_source(&self, source: &str) {
        let mut state = self.state.lock().expect("内存 Store 的锁不会中毒");
        let state = &mut *state;
        // 全表扫一遍：假实现只给测试用，事件数小，不另建来源索引。
        let mut orphaned = Vec::new();
        for (id, (_, sources)) in state.events.iter_mut() {
            if sources.remove(source) && sources.is_empty() {
                orphaned.push(id.clone());
            }
        }
        for id in orphaned {
            if let Some((event, _)) = state.events.remove(&id) {
                Self::apply_to_bucket(&mut state.buckets, &event, false);
            }
        }
    }

    fn token_buckets(&self, since: DateTime<Utc>) -> Vec<TokenBucket> {
        let state = self.state.lock().expect("内存 Store 的锁不会中毒");
        // 键的第一项就是 start，BTreeMap 的顺序已经是「start 升序，同 start 内
        // 先 vendor 后 model」，不必再排。
        state
            .buckets
            .iter()
            .filter(|((start, _, _), _)| *start >= since)
            .map(|(_, bucket)| bucket.clone())
            .collect()
    }

    fn token_buckets_between(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<TokenBucket> {
        if start >= end {
            return Vec::new();
        }
        let state = self.state.lock().expect("内存 Store 的锁不会中毒");
        state
            .buckets
            .range((start, String::new(), String::new())..(end, String::new(), String::new()))
            .map(|(_, bucket)| bucket.clone())
            .collect()
    }
}

// ============================================================ RecordingOutlet

/// 一个把每次调用记下来、什么也不往外发的 [`Outlet`]。
pub struct RecordingOutlet {
    id: String,
    started: Mutex<Vec<OutletContext>>,
    published: Mutex<Vec<Arc<UsageReport>>>,
    emitted: Mutex<Vec<HudEvent>>,
    stopped: Mutex<usize>,
    status: broadcast::Sender<OutletStatus>,
}

impl RecordingOutlet {
    /// `id` 是这个出口的标识，与真实出口一样由调用方给。
    pub fn new(id: impl Into<String>) -> Self {
        let (status, _) = broadcast::channel(64);
        Self {
            id: id.into(),
            started: Mutex::new(Vec::new()),
            published: Mutex::new(Vec::new()),
            emitted: Mutex::new(Vec::new()),
            stopped: Mutex::new(0),
            status,
        }
    }

    /// 每次 [`Outlet::start`] 收到的上下文。
    pub fn started(&self) -> Vec<OutletContext> {
        self.started.lock().expect("记录型出口的锁不会中毒").clone()
    }

    /// 每次 [`Outlet::publish`] 收到的报告。
    pub fn published(&self) -> Vec<Arc<UsageReport>> {
        self.published
            .lock()
            .expect("记录型出口的锁不会中毒")
            .clone()
    }

    /// 每次 [`Outlet::emit`] 收到的事件。
    pub fn emitted(&self) -> Vec<HudEvent> {
        self.emitted.lock().expect("记录型出口的锁不会中毒").clone()
    }

    /// [`Outlet::stop`] 被调用的次数。
    pub fn stopped(&self) -> usize {
        *self.stopped.lock().expect("记录型出口的锁不会中毒")
    }

    /// 测试钩子：往 [`Outlet::status`] 的订阅者推一条状态。
    ///
    /// 广播通道没有订阅者时发送会失败；状态是「没人听就丢」的，这里忽略。
    pub fn push_status(&self, status: OutletStatus) {
        let _ = self.status.send(status);
    }
}

#[async_trait]
impl Outlet for RecordingOutlet {
    fn id(&self) -> &str {
        &self.id
    }

    async fn start(&self, context: OutletContext) -> PortResult<()> {
        self.started
            .lock()
            .expect("记录型出口的锁不会中毒")
            .push(context);
        Ok(())
    }

    fn publish(&self, report: Arc<UsageReport>) {
        self.published
            .lock()
            .expect("记录型出口的锁不会中毒")
            .push(report);
    }

    fn emit(&self, event: HudEvent) {
        self.emitted
            .lock()
            .expect("记录型出口的锁不会中毒")
            .push(event);
    }

    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.status.subscribe()
    }

    async fn stop(&self) -> PortResult<()> {
        *self.stopped.lock().expect("记录型出口的锁不会中毒") += 1;
        Ok(())
    }
}

// =========================================================== FakeAgentAdapter

/// 完全由测试配置好的 [`AgentAdapter`]：不做真的探测，也不做任何 IO。
pub struct FakeAgentAdapter {
    info: AgentInfo,
    installation: Option<Installation>,
    detect_error: Option<PortError>,
    reading: Option<QuotaReading>,
    error: Option<QuotaError>,
    evidence: Option<Vec<Evidence>>,
    offsets: BTreeMap<String, ReadOffset>,
    reset_sources: Vec<String>,
    watched_directories: Vec<String>,
    /// 活动能力每轮用 `offset_of` 问过的文件及问到的答案。
    ///
    /// 能力对象是 `activity(&self, …)` 里新造的，拿不到 `Arc<Self>`，所以记录状态
    /// 单独放在一个 `Arc` 里，adapter 与能力对象各持一份句柄。
    observed_offsets: Arc<Mutex<BTreeMap<String, Option<ReadOffset>>>>,
}

impl FakeAgentAdapter {
    /// 只给描述：没装、没有任何能力。
    pub fn builder(info: AgentInfo) -> FakeAgentAdapterBuilder {
        FakeAgentAdapterBuilder {
            info,
            installation: None,
            detect_error: None,
            reading: None,
            error: None,
            evidence: None,
            offsets: BTreeMap::new(),
            reset_sources: Vec::new(),
            watched_directories: Vec::new(),
        }
    }

    /// 测试钩子：活动能力每轮用 `offset_of` 问过的文件及问到的答案。
    pub fn observed_offsets(&self) -> BTreeMap<String, Option<ReadOffset>> {
        self.observed_offsets
            .lock()
            .expect("假 adapter 的锁不会中毒")
            .clone()
    }
}

/// [`FakeAgentAdapter`] 的构造器。
pub struct FakeAgentAdapterBuilder {
    info: AgentInfo,
    installation: Option<Installation>,
    detect_error: Option<PortError>,
    reading: Option<QuotaReading>,
    error: Option<QuotaError>,
    evidence: Option<Vec<Evidence>>,
    offsets: BTreeMap<String, ReadOffset>,
    reset_sources: Vec<String>,
    watched_directories: Vec<String>,
}

impl FakeAgentAdapterBuilder {
    /// 不给就让 `detect` 报「没装」。
    pub fn installation(mut self, installation: Installation) -> Self {
        self.installation = Some(installation);
        self
    }

    /// 让 `detect` 报「探测本身出错」。
    ///
    /// 端口把「没装」与「探测出错」分成 `Ok(None)` 与 `Err`，Registry 为两者记
    /// 不同的 notice，所以两条路都要能测。给了它就盖过 `installation`。
    pub fn detect_error(mut self, error: PortError) -> Self {
        self.detect_error = Some(error);
        self
    }

    /// 让额度能力的 `read()` 返回这个读数。
    pub fn reading(mut self, reading: QuotaReading) -> Self {
        self.reading = Some(reading);
        self
    }

    /// 让额度能力的 `read()` 返回这个错误。
    pub fn error(mut self, error: QuotaError) -> Self {
        self.error = Some(error);
        self
    }

    /// 给了（哪怕是空列表）才有活动能力。
    pub fn evidence(mut self, evidence: impl IntoIterator<Item = Evidence>) -> Self {
        self.evidence = Some(evidence.into_iter().collect());
        self
    }

    /// 活动能力每轮返回的新偏移：文件路径 → 读完之后的偏移。
    pub fn offsets<S: Into<String>>(
        mut self,
        offsets: impl IntoIterator<Item = (S, ReadOffset)>,
    ) -> Self {
        self.offsets = offsets.into_iter().map(|(k, v)| (k.into(), v)).collect();
        self
    }

    /// 活动能力每轮报「被重写、要撤回」的来源。
    pub fn reset_sources<S: Into<String>>(mut self, sources: impl IntoIterator<Item = S>) -> Self {
        self.reset_sources = sources.into_iter().map(Into::into).collect();
        self
    }

    /// 变化时应触发一次采集的目录。
    pub fn watched_directories<S: Into<String>>(
        mut self,
        directories: impl IntoIterator<Item = S>,
    ) -> Self {
        self.watched_directories = directories.into_iter().map(Into::into).collect();
        self
    }

    pub fn build(self) -> FakeAgentAdapter {
        FakeAgentAdapter {
            info: self.info,
            installation: self.installation,
            detect_error: self.detect_error,
            reading: self.reading,
            error: self.error,
            evidence: self.evidence,
            offsets: self.offsets,
            reset_sources: self.reset_sources,
            watched_directories: self.watched_directories,
            observed_offsets: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
}

#[async_trait]
impl AgentAdapter for FakeAgentAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, _platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        match self.detect_error {
            Some(error) => Err(error),
            None => Ok(self.installation.clone()),
        }
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        // 读数与错误都没给：这个 Agent 没有额度能力。
        if self.reading.is_none() && self.error.is_none() {
            return None;
        }
        Some(Arc::new(FakeQuotaCapability {
            reading: self.reading.clone(),
            error: self.error.clone(),
        }))
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let evidence = self.evidence.clone()?;
        Some(Arc::new(FakeActivityCapability {
            evidence,
            offsets: self.offsets.clone(),
            reset_sources: self.reset_sources.clone(),
            watched_directories: self.watched_directories.clone(),
            observed_offsets: self.observed_offsets.clone(),
        }))
    }
}

struct FakeQuotaCapability {
    reading: Option<QuotaReading>,
    error: Option<QuotaError>,
}

#[async_trait]
impl QuotaCapability for FakeQuotaCapability {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(self
            .reading
            .clone()
            .expect("没有错误就一定配了读数，否则 quota() 会返回 None"))
    }
}

struct FakeActivityCapability {
    evidence: Vec<Evidence>,
    offsets: BTreeMap<String, ReadOffset>,
    reset_sources: Vec<String>,
    watched_directories: Vec<String>,
    observed_offsets: Arc<Mutex<BTreeMap<String, Option<ReadOffset>>>>,
}

#[async_trait]
impl ActivityCapability for FakeActivityCapability {
    fn watched_directories(&self) -> &[String] {
        &self.watched_directories
    }

    async fn collect(
        &self,
        _now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        // 真 adapter 读每个文件前都要问一次上次读到哪里；假的也问一遍并记下来，
        // 测试才能确认回调真的被接上了。被重写的文件本轮从 0 重读，真 adapter
        // 不会问它上次读到哪里，假的也照此跳过，和 ActivityBatch::reset_sources 的契约一致。
        for path in self.offsets.keys() {
            if self.reset_sources.iter().any(|source| source == path) {
                continue;
            }
            self.observed_offsets
                .lock()
                .expect("假 adapter 的锁不会中毒")
                .insert(path.clone(), offset_of(path));
        }
        Ok(ActivityBatch {
            evidence: self.evidence.clone(),
            offsets: self.offsets.clone(),
            reset_sources: self.reset_sources.clone(),
        })
    }
}
