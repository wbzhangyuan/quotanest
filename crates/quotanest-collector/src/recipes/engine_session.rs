//! 额度配方共用的子进程外壳：按行读 stdout、留住 stderr 尾巴、限制输出大小。
//!
//! 这里只管进程的生命周期与字节预算，不认识任何 Agent 的协议：写什么、怎么解析
//! 由 [`super::engine_quota`] 与 [`super::rpc_quota`] 决定。
//!
//! 三点形状：
//!
//! - 「先写请求再订阅也不会漏行」由端口的带缓冲通道天然满足；字节预算在
//!   [`EngineLines::next`] 这一侧结算——超限之前的行照常给出，超限的那一行变成 `Err`，
//!   此后不再有行。
//! - 「stdout 到末尾」就是 [`EngineLines::next`] 返回 `None`，不需要第二个完成信号。
//! - `write_line` 写不进去**咽掉不报**：写不进去就没有答案，最终由总时限或
//!   「引擎先退」那条路报错，不额外造一个失败分支。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use quotanest_core::domain::{QuotaError, QuotaErrorKind};
use quotanest_core::ports::{ProcessRunner, RunningProcess};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// stderr 尾巴保留的字符数，失败时当 [`QuotaError`] 的 detail 用。
const STDERR_TAIL_CHARS: usize = 200;

/// [`EngineSession::finish`] 杀掉进程之后，最多再等多久让 stderr 收尾。
///
/// 先让已经排队的 stderr 行落进尾巴再收工——失败路径的 detail 全靠它。
/// stderr 由一个独立任务在抽，所以这里等的是那个任务结束（通道关掉它就自然结束）。
/// **必须有上限**：子孙进程占着 stderr 管道时它永远不会关，停在这里就是挂死。
const STDERR_SETTLE: Duration = Duration::from_millis(50);

/// 退出码落定之后，再给 stdout 多少时间读到末尾；两个配方的默认值。
///
/// 退出码常常先于管道里排队的行到达，答案也许已经在路上；但只能等有限时长：
/// 子孙进程占着管道时末尾永远不来（见 `IoRunningProcess` 的说明）。
pub const ENGINE_EXIT_DRAIN: Duration = Duration::from_secs(1);

/// 引擎 stdout 的行流，带累计字节预算。只能从 [`EngineSession::take_lines`] 取一次。
pub struct EngineLines {
    receiver: mpsc::Receiver<String>,
    /// stdout 的累计字节预算（含每行行尾的换行符）。
    max_stdout_bytes: u64,
    used: u64,
    /// 到末尾或超预算之后置位，此后一律返回 `None`。
    done: bool,
}

impl EngineLines {
    /// 下一行。
    ///
    /// * `Some(Ok(line))`：引擎的一行 stdout。
    /// * `Some(Err(_))`：累计字节超出预算，错误是
    ///   `QuotaError(engineFailed, "stdout exceeded <N> bytes")`，防止跑飞的引擎把内存吃光。
    /// * `None`：stdout 到末尾。
    ///
    /// 可取消：内部只有一次 `recv().await`，它是 cancel-safe 的，在
    /// `select!` 的别的分支先就绪时丢掉这个 future 不会吃掉任何一行。
    pub async fn next(&mut self) -> Option<Result<String, QuotaError>> {
        if self.done {
            return None;
        }
        let line = self.receiver.recv().await;
        let Some(line) = line else {
            self.done = true;
            return None;
        };
        // 行尾换行符也算进预算，否则把一条超长输出拆成很多短行就能绕过上限。
        self.used += line.len() as u64 + 1;
        if self.used > self.max_stdout_bytes {
            self.done = true;
            return Some(Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                format!("stdout exceeded {} bytes", self.max_stdout_bytes),
            )));
        }
        Some(Ok(line))
    }
}

/// 一次「拉起引擎、读几行、结束进程」的会话。
///
/// 会话一旦 [`EngineSession::start`] 成功就持有进程，调用方**必须**在任何返回路径上
/// 调 [`EngineSession::finish`]，否则子进程会留着不走。stderr 从构造那一刻起就有一个
/// 独立任务在抽，所以失败时尾巴总是攒好的。
pub struct EngineSession {
    process: Arc<dyn RunningProcess>,
    /// stdout 的行流，[`EngineSession::take_lines`] 取走一次。
    lines: Mutex<Option<EngineLines>>,
    /// stderr 的最后若干字符，由下面那个任务往里写。
    stderr_tail: Arc<Mutex<String>>,
    /// 抽 stderr 的任务；[`EngineSession::finish`] 取走并等它收尾。
    stderr_pump: Mutex<Option<JoinHandle<()>>>,
    /// [`EngineSession::finish`] 的幂等锁：真正的收尾只做一次，后来者等它做完。
    finished: tokio::sync::Mutex<bool>,
}

impl EngineSession {
    /// 启动引擎进程。
    ///
    /// `max_stdout_bytes` 是 stdout 的累计字节预算（含每行行尾的换行符）。
    /// 启动失败（找不到可执行文件、权限不足等）返回
    /// `QuotaError(QuotaErrorKind::EngineFailed)`，detail 取端口错误的类型名级别摘要——
    /// 它会随 notices 发到客户端，所以不能带上可执行文件的路径。
    pub async fn start(
        processes: &dyn ProcessRunner,
        executable: &str,
        arguments: &[String],
        working_directory: Option<&str>,
        environment: Option<&BTreeMap<String, String>>,
        max_stdout_bytes: u64,
    ) -> Result<Self, QuotaError> {
        // 失败原因五花八门（找不到文件、权限不足……），对上层都只是「引擎起不来」。
        let process = processes
            .start(executable, arguments, working_directory, environment)
            .await
            .map_err(|error| {
                QuotaError::with_detail(QuotaErrorKind::EngineFailed, error.summary)
            })?;

        let lines = process.take_stdout_lines().map(|receiver| EngineLines {
            receiver,
            max_stdout_bytes,
            used: 0,
            done: false,
        });

        let stderr_tail = Arc::new(Mutex::new(String::new()));
        // stderr 只用来攒失败原因：它自己出错不该影响取数。这个任务在通道关掉
        // （进程退出或被杀）时自然结束。
        let stderr_pump = process.take_stderr_lines().map(|mut receiver| {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                while let Some(line) = receiver.recv().await {
                    let mut tail = tail.lock().expect("stderr 尾巴的锁不会中毒");
                    append_stderr_line(&mut tail, &line);
                }
            })
        });

        Ok(Self {
            process,
            lines: Mutex::new(lines),
            stderr_tail,
            stderr_pump: Mutex::new(stderr_pump),
            finished: tokio::sync::Mutex::new(false),
        })
    }

    /// 取走引擎 stdout 的行流；**只能取一次**，再取返回 `None`。
    ///
    /// 「谁在读」由所有权表达：取走了就是你的，别处再取不到。
    pub fn take_lines(&self) -> Option<EngineLines> {
        self.lines.lock().expect("行流的锁不会中毒").take()
    }

    /// 引擎 stderr 的最后 200 个字符，失败时当诊断信息用；没有输出时是空串。
    pub fn stderr_tail(&self) -> String {
        self.stderr_tail
            .lock()
            .expect("stderr 尾巴的锁不会中毒")
            .clone()
    }

    /// 引擎的退出码；进程还在跑时这个 future 不会完成。[`EngineSession::finish`] 之后必定完成。
    pub async fn exit_code(&self) -> i32 {
        self.process.exit_code().await
    }

    /// 往引擎的 stdin 写一行（实现负责补换行）。写不进去就咽掉，理由见模块文档。
    pub fn write_line(&self, line: &str) {
        let _ = self.process.write_line(line);
    }

    /// 结束会话：杀进程、让 stderr 收尾、等退出码落定。幂等，重复调用只做一次。
    pub async fn finish(&self) {
        let mut done = self.finished.lock().await;
        if *done {
            return;
        }
        *done = true;

        let _ = self.process.kill().await;
        // 先让 stderr 上已经排队的行落进尾巴，再收工：失败路径的 detail 全靠它。
        let pump = self
            .stderr_pump
            .lock()
            .expect("stderr 任务句柄的锁不会中毒")
            .take();
        if let Some(pump) = pump {
            // 到期还没收尾说明管道被子孙进程占着：尾巴收多少算多少，不能停在这里。
            // 丢掉 JoinHandle 只是不再等它，任务本身照常跑完。
            let _ = tokio::time::timeout(STDERR_SETTLE, pump).await;
        }
        // 端口的 `exit_code` 不返回错误，所以这里只剩下等它落定这一件事。
        let _ = self.process.exit_code().await;
    }
}

/// 把一行 stderr 并进尾巴，只留最后 [`STDERR_TAIL_CHARS`] 个字符。
///
/// 按 Unicode 标量（`char`）算，不按字节：截取点永远落在字符边界上，
/// 尾巴不会出现半个字符。
fn append_stderr_line(tail: &mut String, line: &str) {
    if !tail.is_empty() {
        tail.push('\n');
    }
    tail.push_str(line);
    let length = tail.chars().count();
    if length > STDERR_TAIL_CHARS {
        let start = tail
            .char_indices()
            .nth(length - STDERR_TAIL_CHARS)
            .map_or(0, |(index, _)| index);
        tail.drain(..start);
    }
}

/// 引擎在给出答案之前就退出时该报的错。
///
/// `stderr_tail` 非空就用它当 detail（引擎自己打印的原因最有用），否则退回退出码。
/// 两个配方共用这一处，免得同一件事出现两种文案。
pub fn engine_exit_error(stderr_tail: &str, exit_code: i32) -> QuotaError {
    if stderr_tail.is_empty() {
        QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            format!("exited with code {exit_code}"),
        )
    } else {
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, stderr_tail)
    }
}

/// 「引擎在给出答案之前就走了」这条失败路径，两个配方共用。
///
/// 先让会话收尾（退出码落定、stderr 尾巴收齐），再定失败原因。
pub(crate) async fn fail_from_exit(session: &EngineSession) -> QuotaError {
    session.finish().await;
    engine_exit_error(&session.stderr_tail(), session.exit_code().await)
}
