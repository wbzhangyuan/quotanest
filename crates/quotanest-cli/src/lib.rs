//! 守护进程的命令行：`serve` 与 `probe`。
//!
//! 其余子命令（`status` / `pair` / `agents` / `config` / `refresh`）不做——
//! 它们要查询一个正在跑的进程，那是桌面壳的活，见 `docs/06` 第 5 步。
//!
//! # 三点形状
//!
//! 1. **自己解析命令行**，不引 `clap`：要认的选项只有四个，
//!    而用法文本与错误消息的形状要自己说了算（退出码 64 的定义在下面）。
//! 2. **panic 不必显式兜底**：它只会带走所在的那个任务，
//!    调度器与出口各自在自己的任务里。
//! 3. **`--port` / `--history` 的值先当字符串收着**，真正 `parse` 在 [`serve`] 里：
//!    数字写错不是「用法错误」，退出码是 255 不是 64。

use std::io::{self, Write};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Local, TimeDelta, Timelike, Utc};
use quotanest_collector::agents::registry::all_adapters;
use quotanest_collector::config::CollectorConfig;
use quotanest_collector::outlets::lan::discovery::lan_addresses;
use quotanest_collector::platform::{Clock, HostPlatform, host_name, interrupt, system_clock};
use quotanest_collector::store::{JSON_FILE_NAME, StoreError};
use quotanest_collector::wiring::{AssembleError, AssembleOptions, assemble_collector};
use quotanest_core::domain::{AgentInfo, Installation, normalize_quota, quota_notice_text};
use quotanest_core::ports::{Outlet, OutletContext, OutletStatus, Platform, PortResult};
use quotanest_protocol::messages::{HudEvent, Protocol};
use quotanest_protocol::models::{QuotaWindow, UsageReport};
use tokio::sync::broadcast;
use tokio::time::{self, Duration};

// ====================================================================== 退出码

/// 用法错误，照 `package:args` 的 `UsageException`。
pub const EXIT_USAGE: i32 = 64;

/// `probe` 没检测到这个 Agent。
pub const EXIT_NOT_INSTALLED: i32 = 1;

/// `probe` 检测到了，但额度读不出来。
pub const EXIT_QUOTA_ERROR: i32 = 2;

/// 其它没能跑完的情况（端口占用、配置读不出、落盘失败……）。
pub const EXIT_FAILURE: i32 = 255;

// ================================================================== 顶层分发

/// 解析并执行一次调用，返回进程的退出码。
pub async fn run(arguments: &[String]) -> i32 {
    match parse(arguments) {
        Ok(Invocation::Usage(text)) => {
            println!("{text}");
            0
        }
        Ok(Invocation::Serve(args)) => match serve(args).await {
            Ok(()) => 0,
            Err(message) => {
                eprintln!("{message}");
                EXIT_FAILURE
            }
        },
        Ok(Invocation::Probe(agent)) => probe(&agent).await,
        Err(error) => {
            // 用法错误打到 stderr，退出码 64。
            eprintln!("{}", error.text());
            EXIT_USAGE
        }
    }
}

// ================================================================== 命令行解析

/// 解析出来的一次调用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// 打印一份用法（`--help`、`help`、`help <command>`，以及不带任何参数）。
    Usage(String),
    /// 在前台跑主客户端。
    Serve(ServeArgs),
    /// 读一次某个 Agent 的额度：`claude` 或 `codex`。
    Probe(String),
}

/// `serve` 的四个选项。值先原样收着，见模块文档第 3 条。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServeArgs {
    /// `--port` / `-p`：WebSocket/HTTP 端口。
    pub port: String,
    /// `--name` / `-n`：展示给客户端的主客户端名；没给就取主机名。
    pub name: Option<String>,
    /// `--history`：会话与报告的窗口（小时）。采集不看它，账本收全部历史。
    pub history: String,
    /// `--[no-]discovery`：要不要广播局域网信标。
    pub discovery: bool,
}

impl Default for ServeArgs {
    /// 默认值：默认端口、无名字、24 小时、开发现。
    fn default() -> Self {
        Self {
            port: Protocol::DEFAULT_PORT.to_string(),
            name: None,
            history: "24".to_string(),
            discovery: true,
        }
    }
}

/// 用法错误，对应 `package:args` 的 `UsageException`：一句话加一份用法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError {
    /// 哪里写错了。
    pub message: String,
    /// 跟在后面的那份用法，不含命令描述。
    pub usage: String,
}

impl UsageError {
    /// 形状：消息、空行、用法。
    pub fn text(&self) -> String {
        format!("{}\n\n{}", self.message, self.usage)
    }

    fn command_not_found(name: &str) -> Self {
        Self {
            message: format!("Could not find a command named \"{name}\"."),
            usage: root_usage(),
        }
    }

    fn option_not_found(flag: &str, usage: String) -> Self {
        Self {
            message: format!("Could not find an option named \"{flag}\"."),
            usage,
        }
    }

    fn flag_not_found(flag: &str, usage: String) -> Self {
        Self {
            message: format!("Could not find an option or flag \"{flag}\"."),
            usage,
        }
    }

    fn missing_argument(flag: &str, usage: String) -> Self {
        Self {
            message: format!("Missing argument for \"{flag}\"."),
            usage,
        }
    }
}

/// 解析命令行。`arguments` 不含可执行文件自己那一项。
pub fn parse(arguments: &[String]) -> Result<Invocation, UsageError> {
    let Some((command, rest)) = arguments.split_first() else {
        // 一个参数都不给时 CommandRunner 打印用法就完事，退出码 0。
        return Ok(Invocation::Usage(root_help()));
    };
    match command.as_str() {
        "-h" | "--help" => Ok(Invocation::Usage(root_help())),
        "help" => match rest.first().map(String::as_str) {
            None => Ok(Invocation::Usage(root_help())),
            Some("serve") => Ok(Invocation::Usage(command_help(
                SERVE_DESCRIPTION,
                serve_usage(),
            ))),
            Some("probe") => Ok(Invocation::Usage(command_help(
                PROBE_DESCRIPTION,
                probe_usage(),
            ))),
            Some(other) => Err(UsageError::command_not_found(other)),
        },
        "serve" => parse_serve(rest),
        "probe" => parse_probe(rest),
        other => Err(UsageError::command_not_found(other)),
    }
}

/// `serve` 的选项。认 `--name value`、`--name=value`、`-n value`、`-nvalue` 四种写法；
/// 不是选项的位置参数一律忽略。
fn parse_serve(rest: &[String]) -> Result<Invocation, UsageError> {
    let mut args = ServeArgs::default();
    let mut index = 0;
    while index < rest.len() {
        let token = rest[index].clone();
        index += 1;
        match token.as_str() {
            "-h" | "--help" => {
                return Ok(Invocation::Usage(command_help(
                    SERVE_DESCRIPTION,
                    serve_usage(),
                )));
            }
            "--discovery" => args.discovery = true,
            "--no-discovery" => args.discovery = false,
            _ => {
                if let Some(body) = token.strip_prefix("--") {
                    let (name, inline) = split_inline(body);
                    let slot = match name {
                        "port" => &mut args.port,
                        "history" => &mut args.history,
                        "name" => {
                            args.name = Some(take_value(
                                inline,
                                rest,
                                &mut index,
                                "--name",
                                serve_usage(),
                            )?);
                            continue;
                        }
                        _ => {
                            return Err(UsageError::option_not_found(&token, serve_usage()));
                        }
                    };
                    let flag = format!("--{name}");
                    *slot = take_value(inline, rest, &mut index, &flag, serve_usage())?;
                } else if let Some(body) = token.strip_prefix('-')
                    && !body.is_empty()
                {
                    let mut characters = body.chars();
                    let abbreviation = characters.next().expect("刚判断过非空");
                    let inline = characters.as_str();
                    let inline = (!inline.is_empty()).then_some(inline);
                    match abbreviation {
                        'p' => {
                            args.port =
                                take_value(inline, rest, &mut index, "--port", serve_usage())?;
                        }
                        'n' => {
                            args.name = Some(take_value(
                                inline,
                                rest,
                                &mut index,
                                "--name",
                                serve_usage(),
                            )?);
                        }
                        other => {
                            return Err(UsageError::flag_not_found(
                                &format!("-{other}"),
                                serve_usage(),
                            ));
                        }
                    }
                }
                // 其余是位置参数，`serve` 不看。
            }
        }
    }
    Ok(Invocation::Serve(args))
}

/// `probe` 只要一个位置参数：`claude` 或 `codex`。
fn parse_probe(rest: &[String]) -> Result<Invocation, UsageError> {
    let mut positional = Vec::new();
    for token in rest {
        match token.as_str() {
            "-h" | "--help" => {
                return Ok(Invocation::Usage(command_help(
                    PROBE_DESCRIPTION,
                    probe_usage(),
                )));
            }
            _ => {
                if token.starts_with("--") {
                    return Err(UsageError::option_not_found(token, probe_usage()));
                } else if token.starts_with('-') && token.len() > 1 {
                    return Err(UsageError::flag_not_found(&token[..2], probe_usage()));
                }
                positional.push(token.as_str());
            }
        }
    }
    match positional.as_slice() {
        [
            agent @ ("claude" | "codex" | "antigravity" | "gemini-app" | "google-ai-ultra" | "pi"
            | "opencode" | "gemini" | "copilot" | "cursor" | "kimi" | "deepseek" | "glm"
            | "cline" | "roo" | "goose" | "kiro" | "amp" | "droid" | "qwen" | "windsurf"),
        ] => Ok(Invocation::Probe((*agent).to_string())),
        _ => Err(UsageError {
            message: "Expected a single positional argument: claude, codex, or antigravity."
                .to_string(),
            usage: probe_usage(),
        }),
    }
}

/// 拆 `--name=value` 这种写法；没有 `=` 时值在下一个参数里。
fn split_inline(body: &str) -> (&str, Option<&str>) {
    match body.split_once('=') {
        Some((name, value)) => (name, Some(value)),
        None => (body, None),
    }
}

/// 取一个选项的值：行内写法直接用，否则吃掉下一个参数。
fn take_value(
    inline: Option<&str>,
    rest: &[String],
    index: &mut usize,
    flag: &str,
    usage: String,
) -> Result<String, UsageError> {
    if let Some(value) = inline {
        return Ok(value.to_string());
    }
    match rest.get(*index) {
        Some(value) => {
            *index += 1;
            Ok(value.clone())
        }
        None => Err(UsageError::missing_argument(flag, usage)),
    }
}

// ==================================================================== 用法文本

const ROOT_DESCRIPTION: &str = "QuotaNest server: reads AI coding agent quota and activity on this computer and serves it to your other devices.";
const SERVE_DESCRIPTION: &str = "Run the server in the foreground.";
const PROBE_DESCRIPTION: &str =
    "Read one agent's quota once and print it (read-only, for on-device verification).";

/// 根用法，不含描述行——`usageException` 跟的是这一份。
pub fn root_usage() -> String {
    format!(
        "Usage: quotanest <command> [arguments]\n\
         \n\
         Global options:\n\
         -h, --help    Print this usage information.\n\
         \n\
         Available commands:\n\
         \x20 probe   {PROBE_DESCRIPTION}\n\
         \x20 serve   {SERVE_DESCRIPTION}\n\
         \n\
         Run \"quotanest help <command>\" for more information about a command."
    )
}

/// `--help` 打的那一份：描述行加根用法。
pub fn root_help() -> String {
    command_help(ROOT_DESCRIPTION, root_usage())
}

/// `serve` 的用法，不含描述行。默认端口取自协议常量，改了协议这里跟着变。
pub fn serve_usage() -> String {
    format!(
        "Usage: quotanest serve [arguments]\n\
         -h, --help              Print this usage information.\n\
         -p, --port              WebSocket/HTTP port\n\
         \x20                       (defaults to \"{}\")\n\
         -n, --name              Server name shown to clients (default: host name)\n\
         \x20   --history           Session and report window, in hours\n\
         \x20                       (defaults to \"24\")\n\
         \x20   --[no-]discovery    Broadcast the LAN beacon\n\
         \x20                       (defaults to on)\n\
         \n\
         Run \"quotanest help\" to see global options.",
        Protocol::DEFAULT_PORT
    )
}

/// `probe` 的用法，不含描述行。
pub fn probe_usage() -> String {
    "Usage: quotanest probe [arguments]\n\
     -h, --help    Print this usage information.\n\
     \n\
     Run \"quotanest help\" to see global options."
        .to_string()
}

/// `help <command>` 打的那一份：描述行、空行、用法。
fn command_help(description: &str, usage: String) -> String {
    format!("{description}\n\n{usage}")
}

/// 把装配失败翻成给人看的一行；「存档目录里有别的进程占着改不了名」这种
/// 情况要指路，不能让用户对着一句 `Write` 错误干瞪眼。
fn describe_assemble_error(error: AssembleError) -> String {
    if let AssembleError::Store(StoreError::Write { path, .. }) = &error {
        format!(
            "{error}（请检查 {} 所在目录的权限；若同名文件被占用或损坏，手工移走后重试）",
            path.display()
        )
    } else {
        error.to_string()
    }
}

// ======================================================================= serve

/// `quotanest serve`：在前台运行主客户端，直到收到 Ctrl-C 为止。
///
/// 返回 `Err` 的都是「没能跑起来或没能干净收尾」，调用方按 255 退出。
async fn serve(args: ServeArgs) -> Result<(), String> {
    let port: u32 = args
        .port
        .parse()
        .map_err(|_| format!("--port 要一个端口号，收到 \"{}\"", args.port))?;
    let hours: i64 = args
        .history
        .parse()
        .map_err(|_| format!("--history 要一个小时数，收到 \"{}\"", args.history))?;
    if hours <= 0 {
        return Err(format!(
            "--history 要一个正数的小时数，收到 \"{}\"",
            args.history
        ));
    }
    let history = TimeDelta::try_hours(hours)
        .ok_or_else(|| format!("--history 太大，装不进时间跨度：\"{}\"", args.history))?;
    let config = CollectorConfig::load().map_err(|error| format!("读不出配置文件：{error}"))?;
    let server_name = args.name.unwrap_or_else(host_name);

    // 先挂上 Ctrl-C 的监听再开始装配：第一轮采集要花十几秒，这期间按 Ctrl-C 的话，
    // 信号处理器还没装上，进程会被默认动作直接打死——最后一轮采集来不及落盘。
    // 提前订阅之后，启动期间收到的 Ctrl-C 会等启动走完，再走干净的停机。
    let mut interrupted = interrupt().map_err(|error| format!("装不上 Ctrl-C 处理器：{error}"))?;

    let assembly = assemble_collector(AssembleOptions {
        port,
        discovery: args.discovery,
        history,
        // 前台运行时多挂一个只打印的出口：报告和事件都经它落到终端，
        // serve 就不必伸手进任何具体出口的内部。
        extra_outlets: vec![Arc::new(ConsoleOutlet::new())],
        ..AssembleOptions::new(config.clone(), server_name.clone())
    })
    .await
    .map_err(describe_assemble_error)?;

    // 存档那一行走 stderr：stdout 是给人和脚本看的正常输出，不该混进告警。
    if let Some(corrupt) = assembly.corrupt_archive() {
        match &corrupt.backup {
            Some(path) => eprintln!(
                "[store] {}；旧文件已改名为 {}",
                corrupt.detail,
                path.display()
            ),
            None => eprintln!("[store] {}", corrupt.detail),
        }
    }
    // 导入成功也走 stderr：和上面的坏账本告警一样，是账本内容忽然变了的线索，
    // 不该混进 stdout 的正常输出。旧文件固定叫 store.json，与改名到的路径同目录。
    if let Some(renamed) = assembly.imported_archive() {
        let original = assembly.store().path().with_file_name(JSON_FILE_NAME);
        eprintln!(
            "[store] 已从 {} 导入旧存档，原文件改名为 {}",
            original.display(),
            renamed.display()
        );
    }

    // 包一层 Arc：下面的哨兵任务要借一份 assembly 去轮询 store_error()，
    // 主线程还要继续用它 start/stop，两边不能互相搬走所有权。
    let assembly = Arc::new(assembly);

    assembly
        .start()
        .await
        .map_err(|error| format!("主客户端起不来：{error}"))?;

    let bound = assembly
        .bound_port()
        .expect("start 成功之后局域网出口一定绑上了端口");
    let addresses = lan_addresses();
    // 一块网卡都没有（离线的机器）时至少给个回环地址，不然这行是空的。
    let hosts = if addresses.is_empty() {
        vec!["127.0.0.1".to_string()]
    } else {
        addresses
    };
    // 启动横幅：把配对令牌、监听地址等打印出来，方便用户在客户端上手动配对。
    println!("QuotaNest server \"{server_name}\"");
    println!("  port:          {bound}");
    println!(
        "  pairing token: {}   (stored in {})",
        config.token,
        CollectorConfig::file().display()
    );
    println!(
        "  listening on:  {}",
        hosts
            .iter()
            .map(|host| format!("ws://{host}:{bound}{}", Protocol::WEBSOCKET_PATH))
            .collect::<Vec<_>>()
            .join("  ")
    );
    println!(
        "  discovery:     {}",
        if args.discovery {
            format!("UDP broadcast on port {}", Protocol::DISCOVERY_PORT)
        } else {
            "off".to_string()
        }
    );

    // 连接数与出口自己报的毛病（端口写错之类）只在变化时打一行；
    // 存档写失败没有事件可订阅（`Store` 端口的写方法不返回 `Result`），
    // 所以另起一档定时轮询，同样只在变化时打一行。
    let mut status = assembly.lan().status();
    let store_watch = Arc::clone(&assembly);
    let watcher = tokio::spawn(async move {
        let mut connections: i64 = -1;
        let mut last_error: Option<String> = None;
        let mut last_store_error: Option<String> = None;
        let mut store_poll = time::interval(Duration::from_secs(5));
        loop {
            tokio::select! {
                update = status.recv() => match update {
                    Ok(update) => {
                        if i64::from(update.connections) != connections {
                            connections = i64::from(update.connections);
                            println!("[lan] clients: {connections}");
                        }
                        if update.error != last_error {
                            last_error = update.error.clone();
                            if let Some(error) = &last_error {
                                eprintln!("[lan] {error}");
                            }
                        }
                    }
                    // 发端没了：出口停了，没什么可看的了。
                    Err(broadcast::error::RecvError::Closed) => break,
                    // 状态变化太快没跟上：丢掉的那几档不重要，接着看最新的。
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                },
                _ = store_poll.tick() => {
                    let current = store_watch.store_error();
                    if current != last_store_error {
                        last_store_error = current.clone();
                        if let Some(error) = &last_store_error {
                            eprintln!("[store] 存档警告：{error}");
                        }
                    }
                }
            }
        }
    });

    // 阻塞在这里直到收到 Ctrl-C，然后优雅关闭。
    interrupted.recv().await;
    println!("stopping");
    watcher.abort();
    assembly.stop().await;
    Ok(())
}

// ================================================================ 只打印的出口

/// 只往终端打印的出口，`serve` 在前台跑时挂上它观察主客户端在做什么。
///
/// 留在守护进程里而不是进 server 包：`outlets/local` 是 docs/05 第 5 步的事，
/// 这里要的只是两行摘要。
struct ConsoleOutlet {
    /// 自身没有状态可报。端口要一个订阅者，于是握一个从不发东西的发端。
    status: broadcast::Sender<OutletStatus>,
}

impl ConsoleOutlet {
    fn new() -> Self {
        let (status, _) = broadcast::channel(1);
        Self { status }
    }
}

#[async_trait]
impl Outlet for ConsoleOutlet {
    fn id(&self) -> &str {
        "console"
    }

    async fn start(&self, _context: OutletContext) -> PortResult<()> {
        Ok(())
    }

    fn publish(&self, report: Arc<UsageReport>) {
        println!(
            "[report] {}  {} sessions, {} running, {} token buckets",
            format_local(&report.generated_at),
            report.sessions.len(),
            report.turns.iter().filter(|turn| turn.is_running()).count(),
            report.usage.len()
        );
    }

    fn emit(&self, event: HudEvent) {
        println!(
            "[event] {} {} {}",
            format_local(&event.at),
            event.vendor,
            event.title
        );
    }

    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.status.subscribe()
    }

    async fn stop(&self) -> PortResult<()> {
        Ok(())
    }
}

// ======================================================================= probe

/// `quotanest probe <claude|codex>`：只读地跑一次对应 adapter 的额度读取并打印。
///
/// 不写 Store、不发出口，只是真机验收步骤：确认 adapter 在这台机器上真的能
/// 探测到安装、读到额度，归一化之后的窗口长什么样。
async fn probe(agent_id: &str) -> i32 {
    let platform: Arc<dyn Platform> = match HostPlatform::host(None) {
        Ok(platform) => Arc::new(platform),
        Err(error) => {
            eprintln!("{error}");
            return EXIT_FAILURE;
        }
    };
    // 探针也走生产时钟：额度读数的 `observed_at` 取的就是它。
    let clock: Arc<dyn Clock> = Arc::new(system_clock());
    let Some(adapter) = all_adapters(clock)
        .into_iter()
        .find(|candidate| candidate.info().id == agent_id)
    else {
        eprintln!("未知的 Agent：{agent_id}");
        return EXIT_FAILURE;
    };

    let installation = match adapter.detect(&platform).await {
        Ok(Some(installation)) => installation,
        Ok(None) => {
            println!("未检测到 {}", adapter.info().display_name);
            return EXIT_NOT_INSTALLED;
        }
        // 探测失败按「没能跑完」处理，退出码 255。
        Err(error) => {
            eprintln!("{error}");
            return EXIT_FAILURE;
        }
    };
    for line in installation_lines(adapter.info(), &installation) {
        println!("{line}");
    }

    let Some(capability) = adapter.quota(&installation, &platform) else {
        println!("该安装没有额度能力");
        return 0;
    };
    match capability.read().await {
        Ok(reading) => {
            let normalized = normalize_quota(&adapter.info().id, &reading, "probe");
            for line in quota_lines(
                &normalized.windows,
                reading.plan.as_deref(),
                reading.account_id.is_some(),
            ) {
                println!("{line}");
            }
            0
        }
        Err(error) => {
            println!("  {}", quota_notice_text(&error));
            EXIT_QUOTA_ERROR
        }
    }
}

/// 探针的前半截：显示名、可执行文件、版本、数据目录，以及 adapter 留下的私有事实。
///
/// `details` 按键排序输出，结果可复现。
pub fn installation_lines(info: &AgentInfo, installation: &Installation) -> Vec<String> {
    let mut lines = vec![
        info.display_name.clone(),
        format!(
            "  executable:      {}",
            dash(installation.executable.as_deref())
        ),
        format!(
            "  version:         {}",
            dash(installation.version.as_deref())
        ),
        format!(
            "  dataDirectories: {}",
            installation.data_directories.join(", ")
        ),
    ];
    for (key, value) in &installation.details {
        lines.push(format!("  details.{key}: {value}"));
    }
    lines
}

/// 探针的后半截：归一化之后的每个窗口，加上套餐与「有没有账号」。
///
/// 账号只报有无：原始账号标识不出现在任何输出里（隐私靠模型不靠过滤）。
pub fn quota_lines(windows: &[QuotaWindow], plan: Option<&str>, has_account: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for window in windows {
        lines.push(format!("  window: {}", window.id));
        lines.push(format!("    label:          {}", window.label));
        lines.push(format!(
            "    remainingPct:   {}",
            format_fixed1(window.remaining_pct)
        ));
        lines.push(format!(
            "    resetAt:        {}",
            window
                .reset_at
                .map_or_else(|| "-".to_string(), |at| format_local(&at))
        ));
        lines.push(format!(
            "    windowDuration: {}",
            window
                .window_duration
                .map_or_else(|| "-".to_string(), format_duration)
        ));
        lines.push(format!(
            "    modelFamily:    {}",
            dash(window.model_family.as_deref())
        ));
    }
    lines.push(format!("  plan: {}", dash(plan)));
    lines.push(format!("  账号：{}", if has_account { "有" } else { "无" }));
    lines
}

/// 没有值时打一个短横。
fn dash(value: Option<&str>) -> String {
    value.unwrap_or("-").to_string()
}

// ==================================================================== 格式化

/// 按本机时区打一个时间：`2026-09-19 01:54:34.583`，亚毫秒三位不为 0 时写六位小数。
///
/// **探针输出是给人看的，所以用本机时区**——报告里的时间一律 UTC，两者别搞混。
/// 小数位跟着线上的规则走（三位或六位），免得同一个时刻在两处印出不同的位数。
pub fn format_local(value: &DateTime<Utc>) -> String {
    let local = value.with_timezone(&Local);
    let micros = local.nanosecond() % 1_000_000_000 / 1_000;
    let fraction = if micros.is_multiple_of(1_000) {
        format!("{:03}", micros / 1_000)
    } else {
        format!("{micros:06}")
    };
    format!("{}.{fraction}", local.format("%Y-%m-%d %H:%M:%S"))
}

/// 打一段时长：`5:00:00.000000`、`168:00:00.000000`。
/// 小时不补零、分秒各两位、微秒六位。
///
/// 小时**不进位成天**：额度窗口常见 5 小时与 168 小时，写成 `168:00:00` 比
/// `7 天` 更容易与官方文案对上。
pub fn format_duration(value: TimeDelta) -> String {
    // 越界（±2.9 万年）在这里不可能出现，真出现了也只是打印得难看，不该 panic。
    let micros = value.num_microseconds().unwrap_or(0);
    let sign = if micros < 0 { "-" } else { "" };
    let micros = micros.unsigned_abs();
    format!(
        "{sign}{}:{:02}:{:02}.{:06}",
        micros / 3_600_000_000,
        micros / 60_000_000 % 60,
        micros / 1_000_000 % 60,
        micros % 1_000_000
    )
}

/// 保留一位小数，「正好一半」时往**远离 0** 的方向进（`12.25` → `12.3`）。
///
/// 不能用 `{:.1}`：它在正好一半时进到**偶数**（`12.25` → `12.2`），
/// 与人对「四舍五入」的预期不符，而这个数字是直接给人看的百分比。
/// 所以先把这个浮点数的**精确**十进制展开取到 20 位，再按十进制自己判一次。
/// 20 位足够：`remaining_pct` 夹在 0 到 100 之间，这个量级上两个相邻 double 的差
/// 在第 16 位左右就露出来了。
pub fn format_fixed1(value: f64) -> String {
    if !value.is_finite() {
        return format!("{value}");
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let exact = format!("{:.20}", value.abs());
    let (integer, decimals) = exact.split_once('.').expect("精度 20 一定带小数点");
    // 第一位小数留下，后面那些位与「正好一半」比：大于等于就进位。
    // 两串等长，逐字节比就是按数值比。
    let dropped = &decimals[1..];
    let half = format!("5{}", "0".repeat(dropped.len() - 1));
    let digits = format!("{integer}{}", &decimals[..1]);
    let rounded = if dropped >= half.as_str() {
        increment(&digits)
    } else {
        digits
    };
    let (head, tail) = rounded.split_at(rounded.len() - 1);
    format!("{sign}{head}.{tail}")
}

/// 把一串十进制数字加一，带进位（`129` → `130`、`99` → `100`）。
fn increment(digits: &str) -> String {
    let mut bytes = digits.as_bytes().to_vec();
    for index in (0..bytes.len()).rev() {
        if bytes[index] == b'9' {
            bytes[index] = b'0';
        } else {
            bytes[index] += 1;
            return String::from_utf8(bytes).expect("只动了 ASCII 数字");
        }
    }
    format!("1{}", String::from_utf8(bytes).expect("只动了 ASCII 数字"))
}

/// 把标准输出刷干净。进程用 `exit` 退出时不会替我们刷，横幅可能只落一半。
pub fn flush_stdout() {
    let _ = io::stdout().flush();
}
