//! `RpcQuota` 配方的用例。
//!
//! 这里的方法名（`engine/initialize`、`limits/read`……）是随便起的，配方不认识任何
//! 具体 Agent 的协议。时限靠 `#[tokio::test(start_paused = true)]` 的虚拟时间走完。

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_collector::recipes::{RpcCall, RpcParse, RpcQuota};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading, RawWindow};
use quotanest_core::ports::{
    Clock, Platform, PlatformFileSystem, PlatformPaths, PortResult, ProcessRunner, QuotaCapability,
    RunningProcess,
};
use quotanest_core::testing::{FakePlatform, ScriptedProcess};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};

mod common;
use common::{object, written};

const EXECUTABLE: &str = "/bin/engine";

fn observed_at() -> DateTime<Utc> {
    common::utc(2026, 9, 18, 10, 0, 0)
}

/// 观测时刻在一轮读取里纹丝不动，`observed_at` 才能逐字断言。
fn clock() -> Arc<dyn Clock> {
    common::fixed_clock(observed_at())
}

/// 每个用例最后一次 parse 收到的 results 的键，用来断言「谁到齐了、谁缺席」。
type SeenKeys = Arc<Mutex<Option<Vec<String>>>>;

fn parse_of(seen: SeenKeys) -> RpcParse {
    Arc::new(move |results, now| {
        *seen.lock().unwrap() = Some(results.keys().cloned().collect());
        let used = results
            .get("limits/read")
            .and_then(|result| result.get("used"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let plan = results
            .get("profile/read")
            .and_then(|result| result.get("plan"))
            .and_then(Value::as_str)
            .map(str::to_string);
        Ok(QuotaReading {
            observed_at: now,
            windows: vec![RawWindow::new("primary", used)],
            plan,
            account_id: None,
            account_email: None,
        })
    })
}

fn result_line(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error_line(id: &Value, message: &str) -> String {
    common::error_line(id, -32601, message)
}

/// 默认的两个调用：一个必选、一个可选。
fn default_calls() -> Vec<RpcCall> {
    vec![
        RpcCall::new("limits/read"),
        RpcCall::new("profile/read").optional(),
    ]
}

/// 造一个按 `handle` 回话的引擎：`handle` 拿到写进 stdin 的那条消息，返回要吐的行。
fn engine_of<F>(handle: F) -> Arc<ScriptedProcess>
where
    F: Fn(&Map<String, Value>) -> Vec<String> + Send + Sync + 'static,
{
    ScriptedProcess::builder()
        .on_stdin(Arc::new(move |line: &str| {
            let Ok(Value::Object(request)) = serde_json::from_str::<Value>(line) else {
                return Vec::new();
            };
            handle(&request)
        }))
        .build()
}

fn platform_with(engine: Arc<ScriptedProcess>) -> Arc<FakePlatform> {
    common::scripted_platform(EXECUTABLE, engine)
}

fn quota_of(platform: Arc<dyn Platform>, calls: Vec<RpcCall>, seen: SeenKeys) -> RpcQuota {
    RpcQuota::new(
        platform,
        EXECUTABLE,
        vec!["app-server".to_string()],
        RpcCall::new("engine/initialize").with_params(object(json!({"client": "quotanest"}))),
        calls,
        parse_of(seen),
        clock(),
    )
    .with_after_handshake("engine/initialized")
    .with_timeout(Duration::from_secs(5))
    .with_exit_drain(Duration::from_millis(50))
    .with_optional_grace(Duration::from_millis(50))
}

// ================================================================ 正常往返

#[tokio::test(start_paused = true)]
async fn 完整往返_握手_通知_两个调用() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({"ok": true}))],
            Some("limits/read") => vec![result_line(&id, json!({"used": 30}))],
            Some("profile/read") => vec![result_line(&id, json!({"plan": "pro"}))],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine.clone());
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen.clone())
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 30.0);
    assert_eq!(reading.plan.as_deref(), Some("pro"));
    assert_eq!(
        seen.lock().unwrap().clone().unwrap(),
        ["limits/read", "profile/read"]
    );

    let written = written(&engine);
    assert_eq!(written.len(), 4);
    assert_eq!(
        Value::Object(written[0].clone()),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "engine/initialize",
            "params": {"client": "quotanest"},
        })
    );
    assert!(!written[1].contains_key("id"), "通知没有 id");
    assert_eq!(written[1]["method"], json!("engine/initialized"));
    assert_eq!(written[2]["id"], json!(2));
    assert_eq!(written[2]["method"], json!("limits/read"));
    assert_eq!(written[3]["id"], json!(3));
    assert_eq!(written[3]["method"], json!("profile/read"));
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn 可选调用不答复_宽限到期后用手上的结果交差() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            Some("limits/read") => vec![result_line(&id, json!({"used": 12}))],
            // profile/read 故意不回
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen.clone())
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 12.0);
    assert_eq!(reading.plan, None);
    assert_eq!(seen.lock().unwrap().clone().unwrap(), ["limits/read"]);
}

#[tokio::test(start_paused = true)]
async fn 可选调用回_error_记为缺席_不算失败() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            Some("limits/read") => vec![result_line(&id, json!({"used": 55}))],
            Some("profile/read") => vec![error_line(&id, "method not found")],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen.clone())
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 55.0);
    assert_eq!(seen.lock().unwrap().clone().unwrap(), ["limits/read"]);
}

#[tokio::test(start_paused = true)]
async fn 答复乱序到达也正确() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            // limits/read 先不答，等最后一条请求到了再倒着回
            Some("profile/read") => vec![
                result_line(&json!(3), json!({"plan": "max"})),
                result_line(&json!(2), json!({"used": 80})),
            ],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 80.0);
    assert_eq!(reading.plan.as_deref(), Some("max"));
}

#[tokio::test(start_paused = true)]
async fn 通知行_非_json_行_不认识的_id_一律跳过() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![
                "starting app server…".to_string(), // 引擎自己的日志
                json!({"jsonrpc": "2.0", "method": "engine/progress", "params": {}}).to_string(),
                result_line(&id, json!({})),
            ],
            Some("limits/read") => vec![
                json!([1, 2, 3]).to_string(),                // 不是对象
                result_line(&json!(99), json!({"used": 1})), // 没发过的 id
                result_line(&id, json!({"used": 44})),
            ],
            Some("profile/read") => vec![result_line(&id, json!({"plan": "team"}))],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 44.0);
    assert_eq!(reading.plan.as_deref(), Some("team"));
}

#[tokio::test(start_paused = true)]
async fn id_以字符串或浮点数回声_照样认作答复() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let as_text = Value::String(id.to_string());
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&as_text, json!({"ok": true}))],
            Some("limits/read") => vec![result_line(
                &json!(id.as_i64().unwrap() as f64),
                json!({"used": 30}),
            )],
            Some("profile/read") => vec![result_line(&as_text, json!({"plan": "pro"}))],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 30.0);
    assert_eq!(reading.plan.as_deref(), Some("pro"));
}

#[tokio::test(start_paused = true)]
async fn 没有调用时握手答复就能交差() {
    // `calls` 为空时，握手那一步就该交差。
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, Vec::new(), seen.clone())
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 0.0);
    assert!(seen.lock().unwrap().clone().unwrap().is_empty());
}

// ================================================================ 失败路径

#[tokio::test(start_paused = true)]
async fn 必选调用回_error_engine_failed_detail_取_message() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            Some("limits/read") => vec![error_line(&id, "rate limits unavailable")],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine.clone());
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap_err();

    assert_eq!(
        error,
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "rate limits unavailable")
    );
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn 握手回_error_engine_failed() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![error_line(&id, "unsupported client")],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine.clone());
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap_err();

    assert_eq!(
        error,
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "unsupported client")
    );
    // 握手没成功就不该发后面的调用。
    assert_eq!(engine.stdin_lines().len(), 1);
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn parse_返回_quota_error_原样上抛() {
    let engine = engine_of(|request| {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        match request["method"].as_str() {
            Some("engine/initialize") => vec![result_line(&id, json!({}))],
            Some("limits/read") => vec![result_line(&id, json!({"used": 3}))],
            Some("profile/read") => vec![result_line(&id, json!({}))],
            _ => Vec::new(),
        }
    });
    let platform = platform_with(engine.clone());

    let quota = RpcQuota::new(
        platform,
        EXECUTABLE,
        vec!["app-server".to_string()],
        RpcCall::new("engine/initialize"),
        default_calls(),
        Arc::new(
            |_results: &BTreeMap<String, Map<String, Value>>, _now: DateTime<Utc>| {
                Err(QuotaError::new(QuotaErrorKind::NoPlanQuota))
            },
        ),
        clock(),
    )
    .with_after_handshake("engine/initialized");

    let error = quota.read().await.unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::NoPlanQuota));
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn 引擎先退出_engine_failed_detail_取_stderr() {
    let engine = ScriptedProcess::builder()
        .stderr_lines(["app-server crashed"])
        .build();
    let platform = platform_with(engine.clone());
    let exiting = engine.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        exiting.finish(2);
    });
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert!(
        error.detail.as_deref().unwrap().contains("crashed"),
        "detail 应当取 stderr，实际是 {:?}",
        error.detail
    );
    assert_eq!(engine.exit_code().await, 2);
}

#[tokio::test(start_paused = true)]
async fn 引擎不回话_超时并杀进程() {
    let engine = ScriptedProcess::new();
    let platform = platform_with(engine.clone());
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform, default_calls(), seen)
        .with_timeout(Duration::from_millis(100))
        .read()
        .await
        .unwrap_err();

    assert_eq!(error, QuotaError::new(QuotaErrorKind::Timeout));
    assert_eq!(engine.exit_code().await, -1);
}

#[tokio::test(start_paused = true)]
async fn stdout_在握手前就结束_engine_failed_detail_是退出码() {
    let engine = ScriptedProcess::new();
    engine.close_stdout();
    let platform = platform_with(engine);
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap_err();

    assert_eq!(
        error,
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, "exited with code -1")
    );
}

#[tokio::test(start_paused = true)]
async fn 启动失败_engine_failed() {
    let platform = Arc::new(FakePlatform::new());
    let seen: SeenKeys = Arc::default();

    let error = quota_of(platform.clone(), default_calls(), seen)
        .read()
        .await
        .unwrap_err();

    assert_eq!(error.kind, QuotaErrorKind::EngineFailed);
    assert!(platform.started().is_empty());
}

// ================================================================ 退出与排空

#[tokio::test(start_paused = true)]
async fn 退出码先到_答复还在管道里_仍然拿到答案() {
    // 每条答复都晚一拍再回，让退出码抢在前面。
    let engine = LingeringProcess::new(Arc::new(|request: &Map<String, Value>| {
        let Some(id) = request.get("id") else {
            return Vec::new(); // 通知不回
        };
        vec![result_line(id, json!({"used": 30, "plan": "pro"}))]
    }));
    engine.exit(0);
    let platform: Arc<dyn Platform> = Arc::new(LingeringPlatform::new(engine));
    let seen: SeenKeys = Arc::default();

    let reading = quota_of(platform, default_calls(), seen)
        .read()
        .await
        .unwrap();

    assert_eq!(reading.windows[0].used_percent, 30.0);
    assert_eq!(reading.plan.as_deref(), Some("pro"));
}

// ================================ 退出码已落定、两条流还开着的进程

type DelayedHandler = Arc<dyn Fn(&Map<String, Value>) -> Vec<String> + Send + Sync>;

/// `ScriptedProcess` 的 `finish` 会把 stdout 一起关掉，所以「退出码先到、答复还在
/// 管道里」这条路只能靠一个自己写的 [`RunningProcess`]：它的答复都晚 5 毫秒再回。
struct LingeringProcess {
    stdout_tx: mpsc::Sender<String>,
    stdout_rx: Mutex<Option<mpsc::Receiver<String>>>,
    stderr_rx: Mutex<Option<mpsc::Receiver<String>>>,
    on_stdin: DelayedHandler,
    exit: watch::Sender<Option<i32>>,
}

impl LingeringProcess {
    fn new(on_stdin: DelayedHandler) -> Arc<Self> {
        let (stdout_tx, stdout_rx) = mpsc::channel(16);
        let (_stderr_tx, stderr_rx) = mpsc::channel(16);
        let (exit, _) = watch::channel(None);
        Arc::new(Self {
            stdout_tx,
            stdout_rx: Mutex::new(Some(stdout_rx)),
            stderr_rx: Mutex::new(Some(stderr_rx)),
            on_stdin,
            exit,
        })
    }

    /// 让退出码落定，但 stdout 照常开着。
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

    fn write_line(&self, line: &str) -> PortResult<()> {
        let Ok(Value::Object(request)) = serde_json::from_str::<Value>(line) else {
            return Ok(());
        };
        let replies = (self.on_stdin)(&request);
        if replies.is_empty() {
            return Ok(());
        }
        let sender = self.stdout_tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(5)).await;
            for reply in replies {
                let _ = sender.send(reply).await;
            }
        });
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
        Ok(self.process.clone())
    }
}
