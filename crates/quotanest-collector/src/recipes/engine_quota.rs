//! 「拉起引擎，写一行请求，逐行找响应」这一类额度读取的配方。
//!
//! adapter 只填参数：可执行文件、参数、请求行、一个解析函数。协议里的任何常量
//! （请求的 JSON 形状、环境变量名）都属于 adapter，配方不认识它们。
//!
//! 两点形状：[`ParseLine`] 返回 `Result<Option<QuotaReading>, QuotaError>`——
//! 「读不懂这一行」是 `Ok(None)`，「这次取数失败」是 `Err`，类型上就分开；
//! 配方持整个 `Arc<dyn Platform>`（`Platform::processes()` 返回借用，没法单独 `Arc` 化）。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};

use super::engine_session::{ENGINE_EXIT_DRAIN, EngineSession, fail_from_exit};

/// 把一行 stdout 翻译成读数。
///
/// * `Ok(None)`：这一行读不懂，接着读下一行。
/// * `Ok(Some(reading))`：答案，配方立刻收工。
/// * `Err(error)`：adapter 判定出的失败（例如「未登录」），原样上抛，
///   领域层据此出面向用户的文案。
pub type ParseLine =
    Arc<dyn Fn(&str, DateTime<Utc>) -> Result<Option<QuotaReading>, QuotaError> + Send + Sync>;

/// 单次请求、单次响应式引擎的额度能力。
///
/// 流程：启动进程 → 写 `request_line` → 把每行 stdout 交给 [`ParseLine`]，第一个
/// `Ok(Some(_))` 就是答案 → 无条件结束进程。无论成功还是失败，返回前进程一定被杀、
/// 定时器一定被丢掉。
pub struct EngineQuota {
    /// 平台句柄，配方只用它的 `processes()`。
    platform: Arc<dyn Platform>,
    /// 引擎可执行文件的路径。
    executable: String,
    /// 启动引擎的命令行参数。
    arguments: Vec<String>,
    /// 进程的工作目录；`None` 表示沿用调用方的。
    working_directory: Option<String>,
    /// 进程的环境变量；`None` 表示沿用调用方的。
    environment: Option<BTreeMap<String, String>>,
    /// 进程起来之后写进 stdin 的那一行请求。
    request_line: String,
    /// 把一行 stdout 翻译成读数。
    parse_line: ParseLine,
    /// 观测时间的来源。
    clock: Arc<dyn Clock>,
    /// 从进程起来到拿到答案的总时限，超时报 [`QuotaErrorKind::Timeout`]。
    timeout: Duration,
    /// 退出码先于答案落定时，再给 stdout 多少时间读到末尾；默认见 [`ENGINE_EXIT_DRAIN`]。
    exit_drain: Duration,
    /// stdout 的累计字节上限，超出报 `engineFailed`，默认 8 MiB。
    max_stdout_bytes: u64,
}

impl EngineQuota {
    /// 必填项在参数表上，带默认值的那几个用下面的 `with_*` 追加。
    pub fn new(
        platform: Arc<dyn Platform>,
        executable: impl Into<String>,
        arguments: Vec<String>,
        request_line: impl Into<String>,
        parse_line: ParseLine,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            executable: executable.into(),
            arguments,
            working_directory: None,
            environment: None,
            request_line: request_line.into(),
            parse_line,
            clock,
            timeout: Duration::from_secs(30),
            exit_drain: ENGINE_EXIT_DRAIN,
            max_stdout_bytes: 8 * 1024 * 1024,
        }
    }

    /// 进程的工作目录。
    #[must_use]
    pub fn with_working_directory(mut self, directory: impl Into<String>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    /// 进程的环境变量。
    #[must_use]
    pub fn with_environment(mut self, environment: BTreeMap<String, String>) -> Self {
        self.environment = Some(environment);
        self
    }

    /// 从进程起来到拿到答案的总时限。
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// 退出码先于答案落定时，再给 stdout 多少时间读到末尾。
    #[must_use]
    pub fn with_exit_drain(mut self, exit_drain: Duration) -> Self {
        self.exit_drain = exit_drain;
        self
    }

    /// stdout 的累计字节上限。
    #[must_use]
    pub fn with_max_stdout_bytes(mut self, max_stdout_bytes: u64) -> Self {
        self.max_stdout_bytes = max_stdout_bytes;
        self
    }

    /// 会话建好之后的主循环，拆出来是为了让 `read` 在任何返回路径上都能收尾。
    async fn pump(&self, session: &EngineSession) -> Result<QuotaReading, QuotaError> {
        let mut lines = session
            .take_lines()
            .expect("会话刚建好，stdout 的行流还没被取走");

        // stdout 从会话建好那一刻起就在缓冲，先写请求再进循环也不会漏掉早到的行。
        session.write_line(&self.request_line);

        let deadline = tokio::time::sleep(self.timeout);
        let exit = session.exit_code();
        // 退出码落定之后才启用的那段宽限；启用前 `draining` 为假，这一支不参与选择。
        let drain = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(deadline, exit, drain);
        let mut exited = false;
        let mut draining = false;

        loop {
            tokio::select! {
                // 有行就先读行：答案优先于「引擎已经退了」和总时限——
                // 第一个结论说了算，后到的失败不能盖掉已有答案。
                // 偏置不会让时限永远轮不上：stdout 的累计字节预算封住了这一支能连续
                // 就绪多久，跑飞的引擎会先撞上预算而不是无限拖着。
                biased;

                next = lines.next() => match next {
                    Some(Ok(line)) => match (self.parse_line)(&line, self.clock.now()) {
                        Ok(Some(reading)) => return Ok(reading),
                        Ok(None) => {}
                        Err(error) => return Err(error),
                    },
                    // stdout 超上限，它本身已经是一个 QuotaError。
                    Some(Err(error)) => return Err(error),
                    // stdout 读完了还没答案：引擎已经或即将退出。
                    None => return Err(fail_from_exit(session).await),
                },

                _ = &mut exit, if !exited => {
                    // 退出码常常先于管道里排队的行到达，答案也许已经在路上：给 stdout
                    // 一段有限的时间读到末尾——读到答案就在上面收工，读到末尾走 `None`；
                    // 到期还没读完（子孙进程占着管道）就按引擎先退处理。
                    exited = true;
                    draining = true;
                    drain
                        .as_mut()
                        .reset(tokio::time::Instant::now() + self.exit_drain);
                }

                _ = &mut drain, if draining => return Err(fail_from_exit(session).await),

                _ = &mut deadline => return Err(QuotaError::new(QuotaErrorKind::Timeout)),
            }
        }
    }
}

#[async_trait]
impl QuotaCapability for EngineQuota {
    async fn read(&self) -> Result<QuotaReading, QuotaError> {
        // 启动失败时没有进程可收拾，start 直接返回 QuotaError。
        let session = EngineSession::start(
            self.platform.processes(),
            &self.executable,
            &self.arguments,
            self.working_directory.as_deref(),
            self.environment.as_ref(),
            self.max_stdout_bytes,
        )
        .await?;

        let outcome = self.pump(&session).await;
        // 定时器随 `pump` 的栈一起消失；进程无论如何都要收拾干净。
        session.finish().await;
        outcome
    }
}
