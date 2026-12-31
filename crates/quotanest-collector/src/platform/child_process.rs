//! 子进程运行器：core `ProcessRunner` / `RunningProcess` 端口在 `tokio::process` 上的实现。
//!
//! 两条管道（stdout / stderr）在 `start` 返回之前就各自开始排空，所以配方只读 stdout 时
//! 子进程也不会因为 stderr 管道写满而卡死。输出上限与超时是配方的责任，这一层不设上限
//! （见 docs/05 平台层）。
//!
//! 端口给调用方的是有界的 `mpsc::Receiver`。要同时满足「管道必须一直被排空」和
//! 「一行都不许丢」，这里用两段：读管道的任务往无界通道里塞（永不阻塞），
//! 转发任务再慢慢喂给调用方手里的有界接收端。代价是缓冲不设上限，
//! 由配方的字节预算兜住。

use std::collections::BTreeMap;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use quotanest_core::ports::{PortError, PortResult, ProcessRunner, RunningProcess};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, watch};

/// 调用方手里那个有界接收端的容量。满了转发任务会等，读管道那一侧不受影响。
const LINE_CHANNEL_CAPACITY: usize = 256;

/// SIGTERM 之后、改为 SIGKILL 之前等待的时间。
const DEFAULT_TERMINATE_GRACE: Duration = Duration::from_secs(2);

/// 怎么拼「真正要执行的那条命令」。
///
/// **是一个普通的值，不是 `#[cfg]`**：macOS 上的测试也能构造 [`LaunchStyle::Windows`]
/// 并断言 `.cmd` 被包进了 `cmd /C`，否则 Windows 那条分支永远没人测。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LaunchStyle {
    /// POSIX：可执行文件原样拉起，不经 shell，免得参数被二次解析。
    Posix,
    /// Windows：npm 全局安装的 CLI 是 `.cmd` / `.bat` 包装脚本，只有经 `cmd /C` 才拉得起来。
    Windows,
}

impl LaunchStyle {
    /// 当前宿主机该用哪一种。
    pub const fn host() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Posix
        }
    }
}

/// 怎么结束子进程。同样是普通的值，两条策略在任何平台上都能构造、都能测。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TerminationPolicy {
    /// POSIX：先 SIGTERM 礼貌请求退出，`grace` 之后还没退就 SIGKILL。
    GracefulThenForce {
        /// 宽限期。
        grace: Duration,
    },
    /// Windows：没有礼貌请求这回事，`TerminateProcess` 直接强杀。
    ForceOnly,
}

impl TerminationPolicy {
    /// 当前宿主机该用哪一条。
    pub const fn host() -> Self {
        if cfg!(windows) {
            Self::ForceOnly
        } else {
            Self::GracefulThenForce {
                grace: DEFAULT_TERMINATE_GRACE,
            }
        }
    }
}

/// [`plan_spawn`] 算出来的那条命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnPlan {
    /// 真正交给操作系统的可执行文件。
    pub program: String,
    /// 真正交给操作系统的参数表。
    pub arguments: Vec<String>,
}

/// 把「调用方想跑什么」翻译成「操作系统要收到什么」。
///
/// Windows 上 `.cmd` / `.bat` 是批处理包装脚本，不是可执行映像，必须经 `cmd /C`；
/// 其他情况一律原样透传。npm 全局装的 CLI 正是 `.cmd`，所以这一支是常走的。
pub fn plan_spawn(style: LaunchStyle, executable: &str, arguments: &[String]) -> SpawnPlan {
    let lower = executable.to_ascii_lowercase();
    let wrapped =
        style == LaunchStyle::Windows && (lower.ends_with(".cmd") || lower.ends_with(".bat"));
    if wrapped {
        let mut argv = Vec::with_capacity(arguments.len() + 2);
        argv.push("/C".to_string());
        argv.push(executable.to_string());
        argv.extend(arguments.iter().cloned());
        SpawnPlan {
            program: "cmd".to_string(),
            arguments: argv,
        }
    } else {
        SpawnPlan {
            program: executable.to_string(),
            arguments: arguments.to_vec(),
        }
    }
}

/// 用 `tokio::process` 拉起子进程，两条管道都主动排空。
#[derive(Debug, Clone, Copy)]
pub struct IoProcessRunner {
    style: LaunchStyle,
    termination: TerminationPolicy,
}

impl Default for IoProcessRunner {
    fn default() -> Self {
        Self::host()
    }
}

impl IoProcessRunner {
    /// 按宿主机挑拉起方式与结束方式。装配时用这个。
    pub const fn host() -> Self {
        Self {
            style: LaunchStyle::host(),
            termination: TerminationPolicy::host(),
        }
    }

    /// 显式指定两条策略。测试用它在 macOS 上构造出 Windows 的那一套。
    pub const fn new(style: LaunchStyle, termination: TerminationPolicy) -> Self {
        Self { style, termination }
    }

    /// 只改宽限期，别的不变。
    pub const fn with_grace(self, grace: Duration) -> Self {
        Self {
            termination: TerminationPolicy::GracefulThenForce { grace },
            ..self
        }
    }
}

#[async_trait]
impl ProcessRunner for IoProcessRunner {
    /// 启动 `executable`，返回已经在排空两条管道的句柄。
    ///
    /// `environment` 与父进程环境合并：守护进程自己的 `PATH`、`HOME` 对子进程仍然可见，
    /// 调用方只需要给出要覆盖的几项。
    /// 启动失败（可执行文件不存在等）返回 `Err`。
    async fn start(
        &self,
        executable: &str,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>> {
        let plan = plan_spawn(self.style, executable, arguments);
        let mut command = Command::new(&plan.program);
        command
            .args(&plan.arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(directory) = working_directory {
            command.current_dir(directory);
        }
        if let Some(environment) = environment {
            for (key, value) in environment {
                command.env(key, value);
            }
        }
        let child = command
            .spawn()
            .map_err(|_| PortError::new("ProcessStartFailed"))?;
        Ok(Arc::new(IoRunningProcess::new(child, self.termination)))
    }
}

/// 结束子进程的两段：礼貌请求与强杀。经通道交给看护任务执行，因为发信号要用
/// `&mut Child`，而句柄这边只有 `&self`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KillRequest {
    /// POSIX 的 SIGTERM。Windows 上没有对应物，是个空操作。
    Graceful,
    /// POSIX 的 SIGKILL，Windows 的 `TerminateProcess`。
    Force,
}

/// [`IoProcessRunner::start`] 返回的进程句柄。
///
/// 不变量：stdout / stderr 各自的行流在构造函数里就开始排空，管道从进程启动那刻起
/// 一直被读；两条流都只能被**取走一次**，取走之前产出的行留在通道里。
///
/// 两条行流在**管道**读到末尾时结束，不是在进程退出时：子进程若把管道传给了自己的
/// 子孙进程，进程退了管道还可能开着。配方不能拿行流结束当进程结束用，要靠
/// [`RunningProcess::exit_code`] 和自己的时限。
pub struct IoRunningProcess {
    /// 见 [`TerminationPolicy`]。
    termination: TerminationPolicy,
    /// 标准输出的行流，只能取走一次。
    stdout_lines: Mutex<Option<mpsc::Receiver<String>>>,
    /// 标准错误的行流，只能取走一次。
    stderr_lines: Mutex<Option<mpsc::Receiver<String>>>,
    /// 往标准输入写行的入口；`None` 表示已经关了，再写静默丢弃。
    stdin_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// 标准输入是否真的关上了（写入任务收尾完毕）。
    stdin_closed: watch::Receiver<bool>,
    /// 退出码；`None` 表示还在跑。
    exit: watch::Receiver<Option<i32>>,
    /// 把结束请求递给看护任务。
    kill_tx: mpsc::UnboundedSender<KillRequest>,
}

impl Drop for IoRunningProcess {
    fn drop(&mut self) {
        // 额度读取被取消时不会走配方的异步清理，由仍持有进程的看护任务收尾。
        if self.exit.borrow().is_none() {
            let _ = self.kill_tx.send(KillRequest::Force);
        }
    }
}

impl IoRunningProcess {
    fn new(mut child: Child, termination: TerminationPolicy) -> Self {
        // 必须在把 child 交给看护任务之前把 stdin 取出来：`Child::wait()` 会顺手关掉
        // 它手里的 stdin，而这里的 stdin 要留给调用方写请求。
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let stdout_lines = stdout.map(pump_lines);
        let stderr_lines = stderr.map(pump_lines);

        let (stdin_tx, stdin_rx) = mpsc::unbounded_channel::<String>();
        let (closed_tx, stdin_closed) = watch::channel(false);
        spawn_stdin_writer(stdin, stdin_rx, closed_tx);

        let (exit_tx, exit) = watch::channel(None);
        let (kill_tx, kill_rx) = mpsc::unbounded_channel();
        spawn_supervisor(child, kill_rx, exit_tx);

        Self {
            termination,
            stdout_lines: Mutex::new(stdout_lines),
            stderr_lines: Mutex::new(stderr_lines),
            stdin_tx: Mutex::new(Some(stdin_tx)),
            stdin_closed,
            exit,
            kill_tx,
        }
    }

    /// 丢掉写入入口，让写入任务收尾并关上 stdin。**不等它完成**。
    fn detach_stdin(&self) {
        self.stdin_tx.lock().expect("子进程句柄的锁不会中毒").take();
    }

    /// 等到退出码出现为止。
    ///
    /// 看护任务发完退出码就结束，发送端随即析构；`wait_for` 会先看一眼当前值再决定等不等，
    /// 所以「已经退出很久了才来问」这条路径也能立刻拿到码。
    async fn wait_exit(&self) -> i32 {
        let mut exit = self.exit.clone();
        match exit.wait_for(|code| code.is_some()).await {
            Ok(code) => (*code).unwrap_or(-1),
            // 看护任务被运行时掐掉才会走到这里，当 -1 处理，别让调用方永远挂着。
            Err(_) => -1,
        }
    }
}

#[async_trait]
impl RunningProcess for IoRunningProcess {
    fn take_stdout_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stdout_lines
            .lock()
            .expect("子进程句柄的锁不会中毒")
            .take()
    }

    fn take_stderr_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stderr_lines
            .lock()
            .expect("子进程句柄的锁不会中毒")
            .take()
    }

    /// 往 stdin 写一行（自动补 `\n`）。
    ///
    /// 进程已退出或 stdin 已关闭时静默丢弃：请求都很小，写不进去说明这次交互已经结束，
    /// 由 [`RunningProcess::exit_code`] 那条路径去报错，不该在这里报。
    fn write_line(&self, line: &str) -> PortResult<()> {
        let stdin = self.stdin_tx.lock().expect("子进程句柄的锁不会中毒");
        if let Some(sender) = stdin.as_ref() {
            // 无界通道：写入不阻塞，读管道那一侧绝不会被调用方的消费速度反压住。
            // 管道已断（子进程先退出）时写入任务已经没了，send 失败，照样静默丢弃。
            let _ = sender.send(format!("{line}\n"));
        }
        Ok(())
    }

    /// 关闭 stdin，幂等。让等在 EOF 上的子进程（例如 `cat`）能够正常收尾。
    async fn close_stdin(&self) -> PortResult<()> {
        self.detach_stdin();
        let mut closed = self.stdin_closed.clone();
        let _ = closed.wait_for(|done| *done).await;
        Ok(())
    }

    async fn exit_code(&self) -> i32 {
        self.wait_exit().await
    }

    /// 结束子进程并等它真的退出，幂等。
    async fn kill(&self) -> PortResult<()> {
        // 先关 stdin：光靠信号收不掉的子进程，往往会因为读到 EOF 自己退出。
        // **不等它完成**：关闭要先把没写出去的字节冲掉，子进程若从不读 stdin、管道又
        // 已写满，这一等就永远回不来，信号也发不出去。
        self.detach_stdin();
        if self.exit.borrow().is_some() {
            return Ok(());
        }
        match self.termination {
            TerminationPolicy::ForceOnly => {
                let _ = self.kill_tx.send(KillRequest::Force);
            }
            TerminationPolicy::GracefulThenForce { grace } => {
                let _ = self.kill_tx.send(KillRequest::Graceful);
                // 宽限期内没退出（忽略了 SIGTERM，或卡在不可中断的调用里）才升级强杀。
                if tokio::time::timeout(grace, self.wait_exit()).await.is_err() {
                    let _ = self.kill_tx.send(KillRequest::Force);
                }
            }
        }
        // 等到真的回收掉再返回，调用方拿到的「已结束」才算数。
        self.wait_exit().await;
        Ok(())
    }
}

/// 看护任务：独占 `child`，一边等它退出，一边执行发过来的结束请求。
///
/// 发信号要 `&mut Child`，而 `exit_code()` 又得能被多个任务并发等待，两件事不能共用
/// 同一个所有权，所以统一收进一个任务里，外面只经通道与 watch 打交道。
/// `Child::wait()` 是取消安全的，被 `select!` 丢掉不会误把子进程回收掉。
fn spawn_supervisor(
    mut child: Child,
    mut kill_rx: mpsc::UnboundedReceiver<KillRequest>,
    exit_tx: watch::Sender<Option<i32>>,
) {
    tokio::spawn(async move {
        loop {
            tokio::select! {
                status = child.wait() => {
                    // 等不到状态（极少见）当 -1 处理，总比让 exit_code() 永远挂着好。
                    let code = status.map(exit_code_of).unwrap_or(-1);
                    let _ = exit_tx.send(Some(code));
                    break;
                }
                Some(request) = kill_rx.recv() => match request {
                    KillRequest::Graceful => request_graceful(&mut child),
                    KillRequest::Force => {
                        let _ = child.start_kill();
                    }
                },
            }
        }
    });
}

/// POSIX：礼貌地请求退出。
#[cfg(unix)]
fn request_graceful(child: &mut Child) {
    if let Some(pid) = child.id() {
        // SAFETY：对一个尚未被回收的子进程 pid 发 SIGTERM。看护任务还没 await 完
        // `child.wait()`，pid 不会被复用；kill(2) 失败只返回 -1，不动任何内存。
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// Windows：没有礼貌请求这回事，策略上也走不到这里（[`TerminationPolicy::host`]
/// 在 Windows 上给的是 `ForceOnly`）。留个空实现让代码在三平台都编得过。
#[cfg(not(unix))]
fn request_graceful(_child: &mut Child) {}

/// POSIX：被信号结束的进程没有退出码，这里给信号号的相反数
/// （`-15` = SIGTERM，`-9` = SIGKILL）——调用方于是能从一个 `i32` 里同时读出
/// 「正常退出码」和「被哪个信号杀的」。
#[cfg(unix)]
fn exit_code_of(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| -status.signal().unwrap_or(0))
}

/// Windows：退出码总是有的，取不到时当 -1。
#[cfg(not(unix))]
fn exit_code_of(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

/// 写入任务：独占 stdin，把 [`RunningProcess::write_line`] 排进来的行依次写出去。
///
/// 发送端全被丢掉（`close_stdin` 或句柄析构）时关掉 stdin，让等在 EOF 上的子进程收尾，
/// 然后把 `closed` 置真。写失败（管道已断）就地收尾，不往上抛：
/// 子进程先退出是常态，不该让调用方每次写都处理一个错误。
fn spawn_stdin_writer(
    stdin: Option<tokio::process::ChildStdin>,
    mut lines: mpsc::UnboundedReceiver<String>,
    closed: watch::Sender<bool>,
) {
    let Some(mut stdin) = stdin else {
        let _ = closed.send(true);
        return;
    };
    tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
        let _ = stdin.shutdown().await;
        drop(stdin);
        let _ = closed.send(true);
    });
}

/// 把一条字节管道切成行推给调用方。
///
/// 两段而不是一段：读管道那一段往无界通道里塞，**永不阻塞**，所以即使调用方压根
/// 没来取这条流，管道也一直被排空，子进程不会卡在写 stderr 上；转发那一段才按
/// 调用方的速度喂有界接收端。
fn pump_lines<R>(reader: R) -> mpsc::Receiver<String>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<String>();
    let (tx, rx) = mpsc::channel(LINE_CHANNEL_CAPACITY);

    tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        let mut chunk = Vec::new();
        loop {
            chunk.clear();
            match reader.read_until(b'\n', &mut chunk).await {
                // 管道读到末尾。
                Ok(0) => break,
                Ok(_) => {
                    for line in split_chunk(&chunk) {
                        if raw_tx.send(line).is_err() {
                            return;
                        }
                    }
                }
                // 读出错就当这条流结束，别让错误把整个配方打挂。
                Err(_) => break,
            }
        }
    });

    tokio::spawn(async move {
        while let Some(line) = raw_rx.recv().await {
            if tx.send(line).await.is_err() {
                return;
            }
        }
    });

    rx
}

/// 把 `read_until(b'\n')` 读到的一块字节切成行。
///
/// 三条规则：
///
/// - `\n`、`\r\n`、单独的 `\r` 都算行结束；
/// - 非法 UTF-8 字节变成替换字符而不是让整条流报错——子进程往 stdout 混进二进制
///   不该让配方读不到后面的行；
/// - 末尾没有换行符的残余（EOF 前最后一截）也当作一行。
fn split_chunk(chunk: &[u8]) -> Vec<String> {
    let mut body = chunk;
    if body.last() == Some(&b'\n') {
        body = &body[..body.len() - 1];
    }
    if body.last() == Some(&b'\r') {
        body = &body[..body.len() - 1];
    }
    body.split(|byte| *byte == b'\r')
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect()
}
