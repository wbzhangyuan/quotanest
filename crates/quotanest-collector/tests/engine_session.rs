//! `EngineSession` 的用例。
//!
//! 直测这一层，而不是只靠两个额度配方间接盖到：字节预算的边界、
//! stderr 尾巴的拼接与截断、`finish` 的幂等、「自然退出之后不改写退出码」，
//! 以及 `engine_exit_error` 的两条分支。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use quotanest_collector::recipes::{EngineSession, engine_exit_error};
use quotanest_core::domain::QuotaErrorKind;
use quotanest_core::ports::{Platform, PortError, PortResult, ProcessRunner, RunningProcess};
use quotanest_core::testing::{FakePlatform, ScriptedProcess};
use tokio::sync::{mpsc, watch};

const EXECUTABLE: &str = "/bin/engine";

/// 8 MiB，两个配方的默认预算；不关心预算的用例用它。
const ROOMY: u64 = 8 * 1024 * 1024;

fn platform_with(engine: Arc<ScriptedProcess>) -> FakePlatform {
    FakePlatform::builder()
        .fixed_script(EXECUTABLE, engine)
        .build()
}

async fn session_on(platform: &FakePlatform, budget: u64) -> EngineSession {
    EngineSession::start(platform.processes(), EXECUTABLE, &[], None, None, budget)
        .await
        .expect("假平台挂了脚本，启动不会失败")
}

// ================================================================ 启动

#[tokio::test]
async fn 启动失败时报_engine_failed_且_detail_不带可执行文件路径() {
    let platform = FakePlatform::new();

    let Err(error) =
        EngineSession::start(platform.processes(), EXECUTABLE, &[], None, None, ROOMY).await
    else {
        panic!("假平台没挂脚本，启动必须失败");
    };

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    let detail = error.detail.as_deref().unwrap();
    assert!(
        !detail.contains(EXECUTABLE),
        "detail 是类型名级别的摘要，不该带路径，实际是 {detail}"
    );
}

#[tokio::test]
async fn 启动时把参数_工作目录与环境变量原样交给端口() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine.clone());
    let environment = BTreeMap::from([("K".to_string(), "V".to_string())]);

    let session = EngineSession::start(
        platform.processes(),
        EXECUTABLE,
        &["app-server".to_string()],
        Some("/tmp/work"),
        Some(&environment),
        ROOMY,
    )
    .await
    .unwrap();

    assert_eq!(
        engine.arguments().as_deref(),
        Some(["app-server".to_string()].as_slice())
    );
    assert_eq!(engine.working_directory().as_deref(), Some("/tmp/work"));
    assert_eq!(engine.environment(), Some(environment));
    session.finish().await;
}

// ================================================================ 行流

#[tokio::test]
async fn 行流只能取一次() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    assert!(session.take_lines().is_some());
    assert!(session.take_lines().is_none());

    session.finish().await;
}

#[tokio::test]
async fn 按行读到末尾_读完返回_none() {
    let engine = ScriptedProcess::builder()
        .stdout_lines(["first", "second"])
        .build();
    engine.close_stdout();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;
    let mut lines = session.take_lines().unwrap();

    assert_eq!(lines.next().await.unwrap().unwrap(), "first");
    assert_eq!(lines.next().await.unwrap().unwrap(), "second");
    assert!(lines.next().await.is_none());
    // 到末尾之后再问也一直是 None。
    assert!(lines.next().await.is_none());

    session.finish().await;
}

#[tokio::test]
async fn 字节预算含行尾换行符() {
    // "abcde" 是 5 字节，加上行尾换行正好越过 5 的预算：这一条钉住那个 +1，
    // 否则把一条超长输出拆成很多短行就能绕过上限。
    let engine = ScriptedProcess::builder().stdout_lines(["abcde"]).build();
    let platform = platform_with(engine);
    let session = session_on(&platform, 5).await;
    let mut lines = session.take_lines().unwrap();

    let error = lines.next().await.unwrap().unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("stdout exceeded 5 bytes"));

    session.finish().await;
}

#[tokio::test]
async fn 预算刚好用满不算超_下一行才超() {
    // 第一行 "abcd" + 换行 = 5 字节，正好等于预算，不算超；第二行再来就超了。
    let engine = ScriptedProcess::builder()
        .stdout_lines(["abcd", "x"])
        .build();
    let platform = platform_with(engine);
    let session = session_on(&platform, 5).await;
    let mut lines = session.take_lines().unwrap();

    assert_eq!(lines.next().await.unwrap().unwrap(), "abcd");
    assert!(lines.next().await.unwrap().is_err());
    // 超限之后这条流到此为止。
    assert!(lines.next().await.is_none());

    session.finish().await;
}

#[tokio::test]
async fn 预算按_utf8_字节算_不按字符() {
    // "你好" 是 6 字节、2 个字符；预算 5 必须判超。
    let engine = ScriptedProcess::builder().stdout_lines(["你好"]).build();
    let platform = platform_with(engine);
    let session = session_on(&platform, 5).await;
    let mut lines = session.take_lines().unwrap();

    assert!(lines.next().await.unwrap().is_err());

    session.finish().await;
}

// ================================================================ stderr 尾巴

#[tokio::test]
async fn 没有_stderr_输出时尾巴是空串() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    assert_eq!(session.stderr_tail(), "");
}

#[tokio::test]
async fn 多行_stderr_用换行连起来() {
    let engine = ScriptedProcess::builder()
        .stderr_lines(["first", "second"])
        .build();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    assert_eq!(session.stderr_tail(), "first\nsecond");
}

#[tokio::test]
async fn stderr_尾巴只留最后_200_个字符() {
    let noisy = "x".repeat(250);
    let engine = ScriptedProcess::builder()
        .stderr_lines([noisy.clone()])
        .build();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    let tail = session.stderr_tail();
    assert_eq!(tail.chars().count(), 200);
    assert_eq!(tail, noisy[50..]);
}

#[tokio::test]
async fn stderr_超长时截掉的是开头_留下的是结尾() {
    let engine = ScriptedProcess::builder()
        .stderr_lines(["A".repeat(190), "B".repeat(30)])
        .build();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    let tail = session.stderr_tail();
    assert_eq!(tail.chars().count(), 200);
    assert!(tail.ends_with(&"B".repeat(30)));
    // 中间那个换行还在：截的是最前面的 A。
    assert_eq!(tail.matches('\n').count(), 1);
}

// ================================================================ 收尾

#[tokio::test]
async fn finish_之后退出码必定落定() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    assert_eq!(session.exit_code().await, -1);
}

#[tokio::test]
async fn 自然退出之后_finish_不改写退出码() {
    let engine = ScriptedProcess::builder().exit_code(7).build();
    let platform = platform_with(engine);
    let session = session_on(&platform, ROOMY).await;

    session.finish().await;

    assert_eq!(session.exit_code().await, 7);
}

#[tokio::test]
async fn finish_幂等_重复调用只杀一次() {
    let engine = ProbeProcess::new(false);
    let runner = ProbeRunner {
        process: engine.clone(),
    };
    let session = EngineSession::start(&runner, EXECUTABLE, &[], None, None, ROOMY)
        .await
        .unwrap();

    session.finish().await;
    session.finish().await;
    session.finish().await;

    assert_eq!(engine.kills(), 1);
}

#[tokio::test]
async fn write_line_写进标准输入_写不进去也不报错() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine.clone());
    let session = session_on(&platform, ROOMY).await;

    session.write_line("usage-request");
    assert_eq!(engine.stdin_lines(), ["usage-request"]);
    session.finish().await;

    // 换一个写 stdin 一律失败的进程：配方咽掉，不额外造失败分支。
    let failing = ProbeProcess::new(true);
    let runner = ProbeRunner {
        process: failing.clone(),
    };
    let session = EngineSession::start(&runner, EXECUTABLE, &[], None, None, ROOMY)
        .await
        .unwrap();

    session.write_line("usage-request");

    assert!(failing.stdin_lines().is_empty());
    session.finish().await;
}

// ================================================================ 退出错误的文案

#[test]
fn stderr_非空时_退出错误的_detail_取_stderr() {
    let error = engine_exit_error("boom: not logged in", 1);

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("boom: not logged in"));
}

#[test]
fn stderr_为空时_退出错误的_detail_退回退出码() {
    let error = engine_exit_error("", -1);

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert_eq!(error.detail.as_deref(), Some("exited with code -1"));
}

// ================================ 能数 kill 次数、能让 stdin 写失败的进程

/// `ScriptedProcess` 既不数 `kill` 的次数，也从不让 `write_line` 失败；
/// 「finish 幂等」与「写不进去也不报错」两条只能靠它。
struct ProbeProcess {
    stdout_rx: Mutex<Option<mpsc::Receiver<String>>>,
    stderr_rx: Mutex<Option<mpsc::Receiver<String>>>,
    stdin_lines: Mutex<Vec<String>>,
    write_fails: bool,
    kills: AtomicUsize,
    exit: watch::Sender<Option<i32>>,
}

impl ProbeProcess {
    fn new(write_fails: bool) -> Arc<Self> {
        // 发送端当场丢掉：两条流一开始就是「没有输出、已到末尾」。
        let (_stdout_tx, stdout_rx) = mpsc::channel(1);
        let (_stderr_tx, stderr_rx) = mpsc::channel(1);
        let (exit, _) = watch::channel(None);
        Arc::new(Self {
            stdout_rx: Mutex::new(Some(stdout_rx)),
            stderr_rx: Mutex::new(Some(stderr_rx)),
            stdin_lines: Mutex::new(Vec::new()),
            write_fails,
            kills: AtomicUsize::new(0),
            exit,
        })
    }

    fn kills(&self) -> usize {
        self.kills.load(Ordering::SeqCst)
    }

    fn stdin_lines(&self) -> Vec<String> {
        self.stdin_lines.lock().unwrap().clone()
    }
}

#[async_trait]
impl RunningProcess for ProbeProcess {
    fn take_stdout_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stdout_rx.lock().unwrap().take()
    }

    fn take_stderr_lines(&self) -> Option<mpsc::Receiver<String>> {
        self.stderr_rx.lock().unwrap().take()
    }

    fn write_line(&self, line: &str) -> PortResult<()> {
        if self.write_fails {
            return Err(PortError::new("StdinClosed"));
        }
        self.stdin_lines.lock().unwrap().push(line.to_string());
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
        self.kills.fetch_add(1, Ordering::SeqCst);
        self.exit.send_if_modified(|current| match current {
            Some(_) => false,
            None => {
                *current = Some(-1);
                true
            }
        });
        Ok(())
    }
}

/// 直接当 `ProcessRunner` 用：这两条用例不碰文件系统与路径，不需要整个平台。
struct ProbeRunner {
    process: Arc<ProbeProcess>,
}

#[async_trait]
impl ProcessRunner for ProbeRunner {
    async fn start(
        &self,
        _executable: &str,
        _arguments: &[String],
        _working_directory: Option<&str>,
        _environment: Option<&BTreeMap<String, String>>,
    ) -> PortResult<Arc<dyn RunningProcess>> {
        Ok(self.process.clone())
    }
}
