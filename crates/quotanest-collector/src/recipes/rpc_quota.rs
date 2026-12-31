//! 「拉起引擎，行分隔 JSON-RPC 握手后调几个方法」这一类额度读取的配方。
//!
//! adapter 只填参数：可执行文件、握手方法、几个调用、一个解析函数。
//! 方法名与响应字段都属于 adapter，配方只认 JSON-RPC 这层信封。
//!
//! 三点形状：`parse` 拿到的 `results` 是 [`BTreeMap`]（按方法名取值，顺序不进语义，
//! 用有序表只为可复现）；`parse` 返回 `Result<QuotaReading, QuotaError>`，
//! 失败的分类由 adapter 给；配方持 `Arc<dyn Platform>` 而不是 `ProcessRunner`
//! （与 [`super::engine_quota`] 同一条理由）。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind, QuotaReading};
use quotanest_core::ports::{Clock, Platform, QuotaCapability};
use serde_json::{Map, Value, json};

use super::engine_session::{ENGINE_EXIT_DRAIN, EngineSession, fail_from_exit};

/// 握手固定占用的 id。
const HANDSHAKE_ID: i64 = 1;

/// 握手之后要发的一个 JSON-RPC 调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcCall {
    /// JSON-RPC 的 `method`。
    pub method: String,
    /// JSON-RPC 的 `params`，默认空对象。
    pub params: Map<String, Value>,
    /// 结果可缺席：这个调用回 error 或迟迟不答都只算「结果缺席」，不算取数失败——
    /// 老版本引擎可能根本没有这个方法。
    pub optional: bool,
}

impl RpcCall {
    /// 必选调用，空 `params`。
    pub fn new(method: impl Into<String>) -> Self {
        Self {
            method: method.into(),
            params: Map::new(),
            optional: false,
        }
    }

    /// 带 `params`。
    #[must_use]
    pub fn with_params(mut self, params: Map<String, Value>) -> Self {
        self.params = params;
        self
    }

    /// 结果可缺席。
    #[must_use]
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
}

/// 把收集到的「method → result」翻译成读数；缺席的可选调用不在里面。
///
/// 返回 `Err` 表示取数失败，原样上抛，领域层据此出文案。
pub type RpcParse = Arc<
    dyn Fn(&BTreeMap<String, Map<String, Value>>, DateTime<Utc>) -> Result<QuotaReading, QuotaError>
        + Send
        + Sync,
>;

/// 行分隔 JSON-RPC 引擎的额度能力。
///
/// 流程：启动进程 → 发 `handshake`（id 1）→ 收到它的 result 后，先发一条无 id 的
/// `after_handshake` 通知，再把 `calls` 按 id 2、3、… 一次全发 → 按 `method` 收集
/// result → 必选调用到齐（可选也答复或缺席）后交给 `parse`。返回前进程一定被杀、
/// 两个定时器一定被丢掉。
pub struct RpcQuota {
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
    /// 第一个调用，固定用 id 1；它回 error 直接算取数失败。
    handshake: RpcCall,
    /// 握手成功后要发的通知方法名（无 id，引擎不会回）；不需要时为 `None`。
    after_handshake: Option<String>,
    /// 握手之后要发的调用，按给定顺序分配 id 2、3、…。
    calls: Vec<RpcCall>,
    /// 把收集到的 result 翻译成读数。
    parse: RpcParse,
    /// 观测时间的来源。
    clock: Arc<dyn Clock>,
    /// 从进程起来到拿到答案的总时限，超时报 [`QuotaErrorKind::Timeout`]。
    timeout: Duration,
    /// 退出码先于答案落定时，再给 stdout 多少时间读到末尾。
    exit_drain: Duration,
    /// 必选调用全部答复后，再等可选调用多久；到期就用手上的结果交差。
    optional_grace: Duration,
    /// stdout 的累计字节上限，超出报 `engineFailed`，默认 8 MiB。
    max_stdout_bytes: u64,
}

/// 一轮 [`RpcQuota::read`] 里逐行攒起来的东西。
#[derive(Default)]
struct Exchange {
    /// method → result，交给 `parse` 的就是它。
    results: BTreeMap<String, Map<String, Value>>,
    /// id → 调用，只含 `calls`（id ≥ 2）；发出去之后才认这个 id 的答复。
    sent: BTreeMap<i64, RpcCall>,
    /// 已经给出 result 或 error 的 id：可选调用回 error 也记在这里（结果缺席但已了结）。
    settled: BTreeSet<i64>,
    calls_sent: bool,
}

/// 读一行之后该干什么。
enum Step {
    /// 接着读下一行。
    Continue,
    /// 该交差了：把 `results` 交给 `parse`。
    Answer,
    /// 必选齐了、可选还差：给可选一段宽限，到期就用手上的 results 交差。
    Grace,
    /// 取数失败。
    Fail(QuotaError),
}

impl RpcQuota {
    /// 必填项在参数表上，带默认值的那几个用下面的 `with_*` 追加。
    pub fn new(
        platform: Arc<dyn Platform>,
        executable: impl Into<String>,
        arguments: Vec<String>,
        handshake: RpcCall,
        calls: Vec<RpcCall>,
        parse: RpcParse,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            platform,
            executable: executable.into(),
            arguments,
            working_directory: None,
            environment: None,
            handshake,
            after_handshake: None,
            calls,
            parse,
            clock,
            timeout: Duration::from_secs(30),
            exit_drain: ENGINE_EXIT_DRAIN,
            optional_grace: Duration::from_secs(2),
            max_stdout_bytes: 8 * 1024 * 1024,
        }
    }

    /// 握手成功后要发的通知方法名。
    #[must_use]
    pub fn with_after_handshake(mut self, method: impl Into<String>) -> Self {
        self.after_handshake = Some(method.into());
        self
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

    /// 必选调用全部答复后，再等可选调用多久。
    #[must_use]
    pub fn with_optional_grace(mut self, optional_grace: Duration) -> Self {
        self.optional_grace = optional_grace;
        self
    }

    /// 把攒到的 result 交给 `parse`。
    fn answer_with_parse(&self, exchange: &Exchange) -> Result<QuotaReading, QuotaError> {
        (self.parse)(&exchange.results, self.clock.now())
    }

    /// 必选调用到齐了没有。
    fn check_complete(&self, exchange: &Exchange) -> Step {
        if !exchange.calls_sent {
            return Step::Continue;
        }
        let pending = exchange
            .sent
            .iter()
            .filter(|(id, _)| !exchange.settled.contains(*id));
        let mut any_pending = false;
        for (_, call) in pending {
            if !call.optional {
                return Step::Continue; // 还有必选没答复
            }
            any_pending = true;
        }
        if any_pending {
            Step::Grace
        } else {
            Step::Answer
        }
    }

    /// 握手成功之后，先发通知再把 `calls` 一次全发。
    fn send_calls(&self, session: &EngineSession, exchange: &mut Exchange) {
        if let Some(notification) = &self.after_handshake {
            // 通知没有 id，引擎不回它；顺序上必须排在 calls 之前。
            session.write_line(
                &json!({"jsonrpc": "2.0", "method": notification, "params": {}}).to_string(),
            );
        }
        // 按给定顺序分配 id 2、3、…。
        for (id, call) in (HANDSHAKE_ID + 1..).zip(self.calls.iter()) {
            exchange.sent.insert(id, call.clone());
            session.write_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": call.method,
                    "params": Value::Object(call.params.clone()),
                })
                .to_string(),
            );
        }
        exchange.calls_sent = true;
    }

    /// 处理一行 stdout。
    fn on_line(&self, line: &str, session: &EngineSession, exchange: &mut Exchange) -> Step {
        // 引擎的普通日志行或 JSON 标量，都不是协议内容。
        let Some(Value::Object(message)) = try_decode_json(line) else {
            return Step::Continue;
        };
        // 没有 id 的是通知，id 不在已发集合里的是别人的答复，一律跳过。
        let Some(id) = message.get("id").and_then(normalize_id) else {
            return Step::Continue;
        };
        if id != HANDSHAKE_ID && !exchange.sent.contains_key(&id) {
            return Step::Continue;
        }

        if let Some(error) = message.get("error").filter(|value| !value.is_null()) {
            // 握手失败一律算取数失败：后面的调用根本没机会发出去。
            let optional = exchange.sent.get(&id).is_some_and(|call| call.optional);
            if id == HANDSHAKE_ID || !optional {
                return Step::Fail(QuotaError::with_detail(
                    QuotaErrorKind::EngineFailed,
                    error_detail(error),
                ));
            }
            exchange.settled.insert(id); // 可选调用失败＝结果缺席，不算取数失败
            return self.check_complete(exchange);
        }

        if id == HANDSHAKE_ID {
            if exchange.calls_sent {
                return Step::Continue; // 重复的握手答复忽略
            }
            self.send_calls(session, exchange);
            return self.check_complete(exchange); // calls 为空时这里就能交差
        }

        exchange.settled.insert(id);
        let method = exchange.sent[&id].method.clone();
        // 约定 results 的值一定是对象；引擎回标量时包一层，parse 不用做类型判断。
        let result = match message.get("result") {
            Some(Value::Object(object)) => object.clone(),
            other => {
                let mut wrapped = Map::new();
                wrapped.insert("value".to_string(), other.cloned().unwrap_or(Value::Null));
                wrapped
            }
        };
        exchange.results.insert(method, result);
        self.check_complete(exchange)
    }

    /// 会话建好之后的主循环，拆出来是为了让 `read` 在任何返回路径上都能收尾。
    async fn pump(&self, session: &EngineSession) -> Result<QuotaReading, QuotaError> {
        let mut lines = session
            .take_lines()
            .expect("会话刚建好，stdout 的行流还没被取走");
        let mut exchange = Exchange::default();

        session.write_line(
            &json!({
                "jsonrpc": "2.0",
                "id": HANDSHAKE_ID,
                "method": self.handshake.method,
                "params": Value::Object(self.handshake.params.clone()),
            })
            .to_string(),
        );

        let deadline = tokio::time::sleep(self.timeout);
        let exit = session.exit_code();
        // 这两段只在被 reset 之后才启用，启用前对应的布尔位为假，不参与选择。
        let drain = tokio::time::sleep(Duration::ZERO);
        let grace = tokio::time::sleep(Duration::ZERO);
        tokio::pin!(deadline, exit, drain, grace);
        let mut exited = false;
        let mut draining = false;
        let mut gracing = false;

        loop {
            let step = tokio::select! {
                // 有行就先读行：答案优先于「引擎已经退了」和总时限——
                // 第一个结论说了算，后到的失败不能盖掉已有答案。
                // 偏置不会让时限永远轮不上：stdout 的累计字节预算封住了这一支能连续
                // 就绪多久，跑飞的引擎会先撞上预算而不是无限拖着。
                biased;

                next = lines.next() => match next {
                    Some(Ok(line)) => self.on_line(&line, session, &mut exchange),
                    // stdout 超上限，它本身已经是一个 QuotaError。
                    Some(Err(error)) => Step::Fail(error),
                    // stdout 读完了还没答案：引擎已经或即将退出。
                    None => Step::Fail(fail_from_exit(session).await),
                },

                // 必选齐了、可选还差的那段宽限到期：用手上的 results 交差。
                _ = &mut grace, if gracing => Step::Answer,

                _ = &mut exit, if !exited => {
                    // 退出码常常先于管道里排队的答复到达，答案也许已经在路上：给 stdout
                    // 一段有限的时间读到末尾；到期还没读完就按引擎先退处理。
                    exited = true;
                    draining = true;
                    drain
                        .as_mut()
                        .reset(tokio::time::Instant::now() + self.exit_drain);
                    Step::Continue
                }

                _ = &mut drain, if draining => Step::Fail(fail_from_exit(session).await),

                _ = &mut deadline => Step::Fail(QuotaError::new(QuotaErrorKind::Timeout)),
            };

            match step {
                Step::Continue => {}
                Step::Answer => return self.answer_with_parse(&exchange),
                Step::Fail(error) => return Err(error),
                // `grace ??= Timer(...)`：只排一次，后来的 checkComplete 不重排。
                Step::Grace => {
                    if !gracing {
                        gracing = true;
                        grace
                            .as_mut()
                            .reset(tokio::time::Instant::now() + self.optional_grace);
                    }
                }
            }
        }
    }
}

#[async_trait]
impl QuotaCapability for RpcQuota {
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
        // 两个定时器随 `pump` 的栈一起消失；进程无论如何都要收拾干净。
        session.finish().await;
        outcome
    }
}

/// 把答复里的 id 归一成整数：整数原样；整数值的浮点数（JSON 的 `2.0`）取整；
/// 十进制字符串（有的引擎把 id 当字符串回）解析。其余形状返回 `None`，当通知跳过——
/// 否则要等满 timeout 才报错，原因说不清。
fn normalize_id(raw: &Value) -> Option<i64> {
    match raw {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                return Some(value);
            }
            let value = number.as_f64()?;
            (value.is_finite() && value.fract() == 0.0).then_some(value as i64)
        }
        Value::String(text) => text.parse::<i64>().ok(),
        _ => None,
    }
}

/// 解析一行 JSON；不是合法 JSON 时返回 `None`，由调用方当作非协议行跳过。
fn try_decode_json(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok()
}

/// JSON-RPC 的 `error` 取一句诊断信息：有 `message` 用它，否则原样序列化。
fn error_detail(error: &Value) -> String {
    if let Value::String(message) = error.get("message").unwrap_or(&Value::Null) {
        return message.clone();
    }
    error.to_string()
}
