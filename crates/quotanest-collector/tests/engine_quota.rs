//! `EngineQuota` 配方的用例。
//!
//! 全部用 `FakePlatform` + `ScriptedProcess` 回放引擎输出；时限靠
//! `#[tokio::test(start_paused = true)]` 的虚拟时间走完，不花真实时间。
//!
//! `ScriptedProcess::finish()` 会把两条流一起关掉，所以
//! 「退出码先到、答案还在管道里」那条用本文件末尾的 [`LingeringProcess`] 覆盖。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_collector::recipes::{EngineQuota, ParseLine};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, RawWindow};
use quotanest_core::ports::{
    Clock, Platform, PlatformFileSystem, PlatformPaths, PortError, PortResult, ProcessRunner,
    QuotaCapability, RunningProcess,
};
use quotanest_core::testing::{FakePlatform, ScriptedProcess};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

mod common;

const EXECUTABLE: &str = "/bin/engine";

/// 固定的观测时刻。
fn observed_at() -> DateTime<Utc> {
    common::utc(2026, 9, 18, 10, 0, 0)
}

/// 观测时刻在一轮读取里纹丝不动，`observed_at` 才能逐字断言。
fn clock() -> Arc<dyn Clock> {
    common::fixed_clock(observed_at())
}

/// 只认得 `{"usage": <数字>}` 的解析函数，其余行一概返回 `Ok(None)`（读不懂）。
///
/// 不是 JSON 的行由解析函数直接给出 `engineFailed` 这个分类——
/// 失败的分类始终是解析函数的事，配方不替它判断。
fn parse_usage() -> ParseLine {
    Arc::new(|line: &str, now: DateTime<Utc>| {
        let Ok(Value::Object(decoded)) = serde_json::from_str::<Value>(line) else {
            return Err(QuotaError::with_detail(
                QuotaErrorKind::EngineFailed,
                "line is not json",
            ));
        };
        let Some(usage) = decoded.get("usage").and_then(Value::as_f64) else {
            return Ok(None);
        };
        Ok(Some(QuotaReading {
            observed_at: now,
            windows: vec![RawWindow::new("primary", usage)],
            plan: None,
            account_id: None,
            account_email: None,
        }))
    })
}

/// 把一个假平台包成配方要的 `Arc<dyn Platform>`。
fn quota_of(platform: Arc<dyn Platform>) -> EngineQuota {
    EngineQuota::new(
        platform,
        EXECUTABLE,
        vec!["--serve".to_string()],
        "usage-request",
        parse_usage(),
        clock(),
    )
    .with_timeout(Duration::from_secs(5))
    .with_exit_drain(Duration::from_millis(50))
}

/// 挂一个脚本进程的假平台。
fn platform_with(engine: Arc<ScriptedProcess>) -> Arc<FakePlatform> {
    common::scripted_platform(EXECUTABLE, engine)
}

// ================================================================ 正常路径

#[tokio::test(start_paused = true)]
async fn 噪音行之后的答案胜出_进程随后被结束() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["{\"type\":\"noise\"}", "{\"usage\":42}"])
        .build();
    engine.close_stdout(); // 脚本里的行发完，stdout 到末尾
    let platform = platform_with(engine.clone());

    let reading = quota_of(platform).read().await.unwrap();

    assert_eq!(reading.observed_at, observed_at());
    assert_eq!(reading.windows, [RawWindow::new("primary", 42.0)]);
    // 拿到答案后无条件杀进程。
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn 引擎收到请求行才吐答案() {
    let engine = ScriptedProcess::builder()
        .on_stdin(Arc::new(|_line: &str| vec!["{\"usage\":7}".to_string()]))
        .build();
    let platform = platform_with(engine.clone());

    let reading = quota_of(platform).read().await.unwrap();

    assert_eq!(reading.windows[0].used_percent, 7.0);
    // 只写一行请求。
    assert_eq!(engine.stdin_lines(), ["usage-request"]);
}

#[tokio::test(start_paused = true)]
async fn 参数_工作目录与环境变量透传给进程() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["{\"usage\":1}"])
        .build();
    engine.close_stdout();
    let platform = platform_with(engine.clone());
    let environment = BTreeMap::from([("ENGINE_ENTRYPOINT".to_string(), "quotanest".to_string())]);

    let quota = EngineQuota::new(
        platform.clone(),
        EXECUTABLE,
        vec!["-p".to_string(), "--verbose".to_string()],
        "usage-request",
        parse_usage(),
        clock(),
    )
    .with_working_directory("/tmp/work")
    .with_environment(environment.clone());
    quota.read().await.unwrap();

    assert_eq!(platform.started().len(), 1);
    assert_eq!(
        engine.arguments().as_deref(),
        Some(["-p".to_string(), "--verbose".to_string()].as_slice())
    );
    assert_eq!(engine.working_directory().as_deref(), Some("/tmp/work"));
    assert_eq!(engine.environment(), Some(environment));
}

// ================================================================ 失败路径

#[tokio::test(start_paused = true)]
async fn 引擎不吐行_超时并杀进程() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine.clone());

    let error = quota_of(platform)
        .with_timeout(Duration::from_millis(100))
        .read()
        .await
        .unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::Timeout));
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn 引擎在给出答案前退出_engine_failed_detail_取_stderr() {
    let engine = ScriptedProcess::builder()
        .stderr_lines(["boom: not logged in"])
        .build();
    let platform = platform_with(engine.clone());
    // 20 毫秒之后以 1 退出。
    let exiting = engine.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        exiting.finish(1);
    });

    let error = quota_of(platform).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert!(
        error.detail.as_deref().unwrap().contains("boom"),
        "detail 应当取 stderr，实际是 {:?}",
        error.detail
    );
    assert_eq!(engine.exit_code().await, 1);
}

#[tokio::test(start_paused = true)]
async fn stdout_读完仍无答案_engine_failed_detail_取_stderr() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["{\"type\":\"noise\"}"])
        .stderr_lines(["hint"])
        .build();
    engine.close_stdout();
    let platform = platform_with(engine.clone());

    let error = quota_of(platform).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("hint"));
    // stdout 结束但进程还在，由 finish 杀掉。
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn stdout_超出字节上限_engine_failed_并杀进程() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["x".repeat(200)])
        .build();
    let platform = platform_with(engine.clone());

    let error = quota_of(platform)
        .with_max_stdout_bytes(100)
        .read()
        .await
        .unwrap_err();

    assert_eq!(
        error,
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "stdout exceeded 100 bytes")
    );
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn parse_line_返回_quota_error_原样上抛() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["{\"type\":\"login_required\"}"])
        .build();
    let platform = platform_with(engine.clone());

    let quota = EngineQuota::new(
        platform,
        EXECUTABLE,
        vec!["--serve".to_string()],
        "usage-request",
        Arc::new(|_line: &str, _now: DateTime<Utc>| {
            Err(QuotaError::new(QuotaErrorKind::NotLoggedIn))
        }),
        clock(),
    );
    let error = quota.read().await.unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NotLoggedIn));
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn parse_line_读不动这一行时给出的_engine_failed_照样上抛() {
    // 解析函数给出 engineFailed。
    let engine = ScriptedProcess::builder()
        .stdout_lines(["not json at all"])
        .build();
    let platform = platform_with(engine);

    let error = quota_of(platform).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
}

#[tokio::test(start_paused = true)]
async fn 启动失败_engine_failed() {
    let platform = Arc::new(FakePlatform::new());

    let error = quota_of(platform.clone()).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    // detail 会随 notices 发到客户端，所以只留类型名级别的摘要：可执行文件的路径
    // 属于本机信息，不上线协议。
    assert!(
        !error.detail.as_deref().unwrap().contains(EXECUTABLE),
        "detail 不许带上可执行文件路径，实际是 {:?}",
        error.detail
    );
    assert!(platform.started().is_empty());
}

// ================================================================ 退出与排空

#[tokio::test(start_paused = true)]
async fn 退出码先到_答案还在管道里_仍然拿到答案() {
    let engine = LingeringProcess::new();
    engine.exit(0); // 退出码抢在答复前面落定
    let answering = engine.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(5)).await;
        answering.push_stdout("{\"usage\":42}");
    });
    let platform: Arc<dyn Platform> = Arc::new(LingeringPlatform::new(engine));

    let reading = quota_of(platform).read().await.unwrap();

    assert_eq!(reading.windows[0].used_percent, 42.0);
}

#[tokio::test(start_paused = true)]
async fn 退出码先到_排空到期仍无答案_按引擎先退处理() {
    // `exitDrain` 到期那一支。
    let engine = LingeringProcess::new();
    engine.push_stderr("app-server died quietly");
    engine.exit(3);
    let platform: Arc<dyn Platform> = Arc::new(LingeringPlatform::new(engine));

    let error = quota_of(platform).read().await.unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("app-server died quietly"));
}

// ================================ 退出码已落定、两条流还开着的进程

/// `ScriptedProcess` 的 `finish` 会把 stdout 一起关掉，所以「退出码先到、答案还在
/// 管道里」这条路只能靠一个自己写的 [`RunningProcess`]。
struct LingeringProcess {
    stdout_tx: mpsc::Sender<String>,
    stdout_rx: Mutex<Option<mpsc::Receiver<String>>>,
    stderr_tx: mpsc::Sender<String>,
    stderr_rx: Mutex<Option<mpsc::Receiver<String>>>,
    exit: watch::Sender<Option<i32>>,
}

impl LingeringProcess {
    fn new() -> Arc<Self> {
        let (stdout_tx, stdout_rx) = mpsc::channel(16);
        let (stderr_tx, stderr_rx) = mpsc::channel(16);
        let (exit, _) = watch::channel(None);
        Arc::new(Self {
            stdout_tx,
            stdout_rx: Mutex::new(Some(stdout_rx)),
            stderr_tx,
            stderr_rx: Mutex::new(Some(stderr_rx)),
            exit,
        })
    }

    fn push_stdout(&self, line: &str) {
        self.stdout_tx.try_send(line.to_string()).unwrap();
    }

    fn push_stderr(&self, line: &str) {
        self.stderr_tx.try_send(line.to_string()).unwrap();
    }

    /// 让退出码落定，但两条输出流照常开着。
    fn exit(&self, code: i32) {
        self.exit.send_if_modified(|current| match current {
            Some(_) => false,
            None => {
                *current = Some(code);
                true
            }
        });
    }
}

#[async_trait]
impl RunningProcess for LingeringProcess {
    fn take_stdout_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stdout_rx.lock().unwrap().take()
    }

    fn take_stderr_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stderr_rx.lock().unwrap().take()
    }

    fn write_line(&self, _line: &str) -> PortResult<()> {
        Ok(())
    }

    async fn close_stdin(&self) -> PortResult<()> {
        Ok(())
    }

    async fn exit_code(&self) -> i32 {
        let mut receiver = self.exit.subscribe();
        loop {
            let current = *receiver.borrow_and_update();
            if let Some(code) = current {
                return code;
            }
            if receiver.changed().await.is_err() {
                return -1;
            }
        }
    }

    async fn kill(&self) -> PortResult<()> {
        self.exit(-1);
        Ok(())
    }
}

/// 只把 `processes()` 换成上面那个进程，其余照旧走假平台。
struct LingeringPlatform {
    fake: FakePlatform,
    runner: LingeringRunner,
}

impl LingeringPlatform {
    fn new(process: Arc<LingeringProcess>) -> Self {
        Self {
            fake: FakePlatform::new(),
            runner: LingeringRunner { process },
        }
    }
}

impl Platform for LingeringPlatform {
    fn paths(&self) -> &dyn PlatformPaths {
        self.fake.paths()
    }

    fn environment(&self) -> &BTreeMap<String, String> {
        self.fake.environment()
    }

    fn fs(&self) -> &dyn PlatformFileSystem {
        self.fake.fs()
    }

    fn processes(&self) -> &dyn ProcessRunner {
        &self.runner
    }
}

struct LingeringRunner {
    process: Arc<LingeringProcess>,
}

#[async_trait]
impl ProcessRunner for LingeringRunner {
    async fn start(
        &self,
        _executable: &str,
        _arguments: &[String],
        _working_directory: Option<&str>,
        _environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>> {
        let _ = PortError::new("unused");
        Ok(self.process.clone())
    }
}
