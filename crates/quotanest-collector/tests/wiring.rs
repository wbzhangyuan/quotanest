//! `wiring.rs` 的接线。能写这些用例全靠 [`assemble_collector_with`] 把平台与时钟
//! 提到参数上——直接取宿主平台和系统时钟的话，一条都写不动。
//!
//! 装配是「谁接谁」的事实，所以每条用例钉的都是一个接缝：出口有哪些、顺序如何，
//! adapter 的顺序，出口私有配置的键与值，身份字段从哪来，存档落在哪个路径，
//! 时钟是不是真的系统时钟，以及坏存档那条「先留一份尸体」。
//!
//! 全部走 [`assemble_collector_with`]，平台的 `HOME` 指向临时目录——真实的
//! `~/.quotanest/store.sqlite` 一个字节都不碰。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{TimeDelta, Utc};
use quotanest_collector::config::CollectorConfig;
use quotanest_collector::platform::{HostPlatform, PathFlavor, system_clock};
use quotanest_collector::store::sqlite_store::{SqliteStore, SqliteStoreOptions};
use quotanest_collector::wiring::{AssembleOptions, CollectorAssembly, assemble_collector_with};
use quotanest_core::ports::{
    Clock, Outlet, OutletContext, OutletStatus, Platform, PortResult, ReadOffset, Store,
};
use quotanest_protocol::messages::{HudEvent, Protocol};
use quotanest_protocol::models::UsageReport;
use tempfile::TempDir;
use tokio::sync::broadcast;

// ------------------------------------------------------------------ 测试工具

/// 一套指向临时目录的平台：`HOME` 与 `USERPROFILE` 都填上，三个 flavor 都能用。
fn platform(home: &Path) -> Arc<dyn Platform> {
    let home = home.to_string_lossy().into_owned();
    let environment = BTreeMap::from([
        ("HOME".to_string(), home.clone()),
        ("USERPROFILE".to_string(), home),
    ]);
    Arc::new(HostPlatform::new(PathFlavor::host(), environment).expect("主目录给了就构造得出"))
}

fn clock() -> Arc<dyn Clock> {
    Arc::new(system_clock())
}

/// 这套平台上存档该落的位置：`<appData>/store.sqlite`。
fn store_path(platform: &Arc<dyn Platform>) -> PathBuf {
    PathBuf::from(SqliteStore::default_path(platform.paths()))
}

fn config() -> CollectorConfig {
    CollectorConfig {
        token: "token-24".to_string(),
        server_id: "server-12".to_string(),
        secret: "secret-32".to_string(),
    }
}

/// 装一套出来。`options` 里没写到的字段取 [`AssembleOptions::new`] 的缺省。
async fn assemble(home: &TempDir, options: impl FnOnce(&mut AssembleOptions)) -> CollectorAssembly {
    let platform = platform(home.path());
    let mut assembled = AssembleOptions::new(config(), "test-host");
    options(&mut assembled);
    assemble_collector_with(assembled, platform, clock())
        .await
        .expect("装得出来")
}

/// 只用来占位的第二个出口，验证 `extra_outlets` 接在局域网出口后面。
struct SilentOutlet {
    id: String,
    status: broadcast::Sender<OutletStatus>,
}

impl SilentOutlet {
    fn new(id: &str) -> Self {
        let (status, _) = broadcast::channel(1);
        Self {
            id: id.to_string(),
            status,
        }
    }
}

#[async_trait]
impl Outlet for SilentOutlet {
    fn id(&self) -> &str {
        &self.id
    }
    async fn start(&self, _context: OutletContext) -> PortResult<()> {
        Ok(())
    }
    fn publish(&self, _report: Arc<UsageReport>) {}
    fn emit(&self, _event: HudEvent) {}
    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.status.subscribe()
    }
    async fn stop(&self) -> PortResult<()> {
        Ok(())
    }
}

// ------------------------------------------------------------------- 接线本身

#[tokio::test]
async fn 局域网出口排在最前额外出口按给定顺序接在后面() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |options| {
        options.extra_outlets = vec![
            Arc::new(SilentOutlet::new("console")),
            Arc::new(SilentOutlet::new("relay")),
        ];
    })
    .await;

    let ids: Vec<&str> = assembly
        .runtime()
        .outlets()
        .iter()
        .map(|outlet| outlet.id())
        .collect();
    assert_eq!(ids, ["lan", "console", "relay"]);
    // 守护进程要从局域网出口拿端口和连接数，句柄必须是同一个。
    assert!(Arc::ptr_eq(
        &(Arc::clone(assembly.lan()) as Arc<dyn Outlet>),
        &assembly.runtime().outlets()[0]
    ));
}

#[tokio::test]
async fn adapter的顺序就是registry给的顺序() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |_| {}).await;

    let vendors: Vec<String> = assembly
        .runtime()
        .registry()
        .adapters()
        .iter()
        .map(|adapter| adapter.info().id.clone())
        .collect();
    let expected: Vec<String> = quotanest_collector::agents::registry::all_adapters(clock())
        .iter()
        .map(|adapter| adapter.info().id.clone())
        .collect();
    assert_eq!(vendors, expected);
    // 顺序即报告里各 Agent 的顺序，钉死具体的值，换序要在这里先红一次。
    assert_eq!(
        vendors,
        [
            "claude",
            "codex",
            "antigravity",
            "gemini-app",
            "google-ai-ultra",
            "pi",
            "opencode",
            "gemini",
            "copilot",
            "cursor",
            "kimi",
            "deepseek",
            "glm",
            "cline",
            "roo",
            "goose",
            "kiro",
            "amp",
            "droid",
            "qwen",
            "windsurf",
        ]
    );
}

#[tokio::test]
async fn 局域网出口的私有配置是端口与发现开关且一律是字符串() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |options| {
        options.port = 0;
        options.discovery = false;
    })
    .await;

    assert_eq!(
        assembly.runtime().config().outlet_config,
        BTreeMap::from([(
            "lan".to_string(),
            BTreeMap::from([
                ("port".to_string(), "0".to_string()),
                // LanOutlet 只认精确的 'false' 为关闭。
                ("discovery".to_string(), "false".to_string()),
            ])
        )])
    );
}

#[tokio::test]
async fn 开着发现时发现开关是字符串true端口原样带过去() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |options| {
        options.port = u32::from(Protocol::DEFAULT_PORT);
        options.discovery = true;
    })
    .await;

    let lan = &assembly.runtime().config().outlet_config["lan"];
    assert_eq!(lan["discovery"], "true");
    assert_eq!(lan["port"], Protocol::DEFAULT_PORT.to_string());
}

#[tokio::test]
async fn 身份三件套来自配置文件名称与保留期来自选项() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |options| {
        options.history = TimeDelta::hours(6);
    })
    .await;

    let runtime_config = assembly.runtime().config();
    assert_eq!(runtime_config.server_id, "server-12");
    assert_eq!(runtime_config.token, "token-24");
    // 账号标识的 HMAC 密钥与配对令牌分开传，换配对令牌不该换账号。
    assert_eq!(runtime_config.secret, "secret-32");
    assert_eq!(runtime_config.server_name, "test-host");
    assert_eq!(runtime_config.history, TimeDelta::hours(6));
    assert!(runtime_config.disabled_agents.is_empty());
}

/// 装出来的时钟**必须是直读墙钟的那一个**，不是从单调时钟派生墙钟的测试替身。
///
/// 两条断言各钉一半，缺一条都漏得掉：
///
/// - 前一条（与墙钟同步）只能排除「基准时刻取错了」，`TokioClock` 刚装出来时
///   与墙钟的差是零，照样过；
/// - 后一条（虚拟时间推进一小时，时钟不动）才排除「用运行时时钟派生墙钟」。
///   `start_paused` 下 `TokioClock::now()` 会跟着跳走一小时，而墙钟只走了几微秒。
///   生产的「现在」要跟随系统的时间校正、与 tokio 的时间无关，这一条就是那句话
///   可执行的形式。
#[tokio::test(start_paused = true)]
async fn 时钟是直读墙钟的系统时钟() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |_| {}).await;
    let clock = assembly.runtime().clock();

    let drift = clock.now() - Utc::now();
    assert!(
        drift.abs() < TimeDelta::seconds(5),
        "装出来的时钟应当就是墙钟，差了 {drift}"
    );

    let before = clock.now();
    tokio::time::advance(std::time::Duration::from_secs(3600)).await;
    let moved = clock.now() - before;
    assert!(
        moved.abs() < TimeDelta::seconds(60),
        "虚拟时间推进一小时，墙钟不该跟着跳；这里跳了 {moved}，说明装的是从运行时时钟派生的测试替身"
    );
}

#[tokio::test]
async fn 起之前还没有绑定端口() {
    let home = TempDir::new().expect("建得出临时目录");

    let assembly = assemble(&home, |_| {}).await;

    assert_eq!(assembly.bound_port(), None);
}

// --------------------------------------------------------------------- 存档

#[tokio::test]
async fn 存档落在应用数据目录下的store点sqlite并且载入时读得回来() {
    let home = TempDir::new().expect("建得出临时目录");
    let platform = platform(home.path());
    let path = store_path(&platform);
    let app_data = match PathFlavor::host() {
        PathFlavor::Windows => home.path().join("AppData/Roaming/quotanest"),
        _ => home.path().join(".quotanest"),
    };
    assert_eq!(path, app_data.join("store.sqlite"));
    // 先用同一个实现写一份出来，装配时应当读得回去。
    {
        let store =
            SqliteStore::open(SqliteStoreOptions::new(path.clone(), clock())).expect("开得出存储");
        store.save_offset("/work/a.jsonl", ReadOffset::new(42));
    }

    let assembly = assemble_collector_with(
        AssembleOptions::new(config(), "test-host"),
        platform,
        clock(),
    )
    .await
    .expect("装得出来");

    assert_eq!(
        assembly.runtime().store().offset("/work/a.jsonl"),
        Some(ReadOffset::new(42))
    );
    assert!(assembly.corrupt_archive().is_none());
}

#[tokio::test]
async fn 坏存档先改名留一份尸体再从空账本开始() {
    let home = TempDir::new().expect("建得出临时目录");
    let platform = platform(home.path());
    let path = store_path(&platform);
    fs::create_dir_all(path.parent().expect("有父目录")).expect("建得出目录");
    fs::write(&path, "这不是一个 SQLite 数据库").expect("写得进去");

    let assembly = assemble_collector_with(
        AssembleOptions::new(config(), "test-host"),
        platform,
        clock(),
    )
    .await
    .expect("坏存档不该拦住装配");

    // 尸体还在旁边，内容一个字节都没动。
    let corrupt = assembly.corrupt_archive().expect("应当记下这次损坏");
    let backup = corrupt.backup.as_ref().expect("改名应当成功");
    assert!(
        backup
            .file_name()
            .expect("有文件名")
            .to_string_lossy()
            .starts_with("store.sqlite.corrupt-"),
        "尸体的名字不对：{}",
        backup.display()
    );
    assert_eq!(
        fs::read_to_string(backup).expect("读得出尸体"),
        "这不是一个 SQLite 数据库"
    );
    // 原路径上是一个崭新的空库，账本从零开始。
    assert_eq!(assembly.runtime().store().offset("/work/a.jsonl"), None);
    assert!(assembly.store().usage_events().is_empty());
    assert!(assembly.runtime().store().retained_report().is_none());
}

#[tokio::test]
async fn 再坏一次不会覆盖上一具尸体() {
    let home = TempDir::new().expect("建得出临时目录");
    let platform = platform(home.path());
    let path = store_path(&platform);
    fs::create_dir_all(path.parent().expect("有父目录")).expect("建得出目录");

    let mut corpses = Vec::new();
    for round in 0..2 {
        fs::write(&path, format!("坏第 {round} 次")).expect("写得进去");
        let assembly = assemble_collector_with(
            AssembleOptions::new(config(), "test-host"),
            Arc::clone(&platform),
            clock(),
        )
        .await
        .expect("坏存档不该拦住装配");
        corpses.push(
            assembly
                .corrupt_archive()
                .expect("应当记下这次损坏")
                .backup
                .clone()
                .expect("改名应当成功"),
        );
    }

    assert_ne!(corpses[0], corpses[1]);
    assert_eq!(
        fs::read_to_string(&corpses[0]).expect("读得出"),
        "坏第 0 次"
    );
    assert_eq!(
        fs::read_to_string(&corpses[1]).expect("读得出"),
        "坏第 1 次"
    );
}

#[tokio::test]
async fn 写进去的偏移当场就提交了停机不必再落盘() {
    let home = TempDir::new().expect("建得出临时目录");
    let platform = platform(home.path());
    let path = store_path(&platform);

    let assembly = assemble_collector_with(
        AssembleOptions::new(config(), "test-host"),
        Arc::clone(&platform),
        clock(),
    )
    .await
    .expect("装得出来");
    assembly
        .runtime()
        .store()
        .save_offset("/work/b.jsonl", ReadOffset::new(7));

    assembly.stop().await;

    // 另开一个句柄读同一个文件：写方法返回时就已经提交，停机路径不做任何收尾。
    let reopened = SqliteStore::open(SqliteStoreOptions::new(path, clock())).expect("打得开");
    assert_eq!(
        reopened.offset("/work/b.jsonl"),
        Some(ReadOffset::new(7)),
        "最后一轮采集没落盘"
    );
}

/// 使用原装配的三家 adapter；计数点是供应商进程端口，转录使用真实 Antigravity 解析器。
#[tokio::test(start_paused = true)]
async fn 关闭余额时所有进程调用为零_本机账本继续_重开立即恢复() {
    use quotanest_core::testing::{FakePlatform, RecordingOutlet, ScriptedProcess, TokioClock};
    let home = TempDir::new().unwrap();
    let now: chrono::DateTime<Utc> = "2026-11-28T12:00:00Z".parse().unwrap();
    let path =
        "/home/qa/.gemini/antigravity/brain/conversation/.system_generated/logs/transcript.jsonl";
    let record =
        |index, input| {
            serde_json::json!({
            "step_index": index, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-11-28T11:59:00Z", "model": "gemini-4-neon-high",
            "input_tokens": input, "output_tokens": 10
        }).to_string() + "\n"
        };
    let mut fake = FakePlatform::builder()
        .home("/home/qa")
        .app_data(home.path().to_string_lossy())
        .executable_search_path(["/fixture-bin"])
        .file(path, record(1, 100));
    for vendor in ["claude", "codex", "agy"] {
        let executable = format!("/fixture-bin/{vendor}");
        fake = fake.file(&executable, "").script(
            executable,
            Arc::new(|_| {
                ScriptedProcess::builder()
                    .stdout_lines(Vec::<String>::new())
                    .exit_code(2)
                    .build()
            }),
        );
    }
    let platform = Arc::new(fake.build());
    let outlet = Arc::new(RecordingOutlet::new("record"));
    let mut options = AssembleOptions::new(config(), "qa");
    options.port = 0;
    options.discovery = false;
    options
        .extra_outlets
        .push(Arc::clone(&outlet) as Arc<dyn Outlet>);
    let assembly =
        assemble_collector_with(options, platform.clone(), Arc::new(TokioClock::new(now)))
            .await
            .unwrap();

    // 冷启动有旧余额与查询错误，首次发布同样不得展示它们。
    let mut cached = UsageReport::empty(now - TimeDelta::minutes(1));
    cached.quotas.push(quotanest_protocol::models::QuotaWindow {
        id: "codex:cached".into(),
        vendor: "codex".into(),
        label: "cached".into(),
        remaining_pct: 71.0,
        observed_at: now,
        reset_at: None,
        window_duration: None,
        account_key: None,
        model_family: None,
    });
    cached.notices.insert("claude".into(), "old error".into());
    assembly.store().retain(&cached);

    let runtime = assembly.runtime();
    runtime.set_quota_fetch_rules(BTreeMap::new(), Some(60));
    runtime.set_quota_fetch_enabled(false);
    assembly.start().await.unwrap();
    runtime.scheduler().wait_quota_round().await;
    assert_eq!(
        runtime.scheduler().detected_vendors(),
        ["antigravity", "claude", "codex"]
    );
    assert!(platform.started().is_empty(), "冷启动");
    assert!(
        outlet
            .published()
            .iter()
            .all(|report| report.quotas.is_empty() && report.notices.is_empty())
    );
    let total = || {
        assembly
            .store()
            .token_buckets_between(now - TimeDelta::hours(1), now + TimeDelta::hours(2))
            .iter()
            .map(|bucket| bucket.input + bucket.output)
            .sum::<u64>()
    };
    assert_eq!(total(), 110);

    // 聚焦/面板消费的状态和缓存只读，随后验证后台定时与显式强刷。
    let _ = runtime.status();
    let _ = assembly.store().retained_report();
    tokio::time::sleep(std::time::Duration::from_secs(601)).await;
    assert!(platform.started().is_empty(), "多轮后台定时");
    platform.replace_file(path, &(record(1, 100) + &record(2, 50)), 0);
    runtime.refresh().await;
    assert!(platform.started().is_empty(), "手动强刷");
    assert_eq!(total(), 170);

    runtime.set_quota_fetch_enabled(true);
    // 不借助手工刷新激活请求。大量虚拟秒数之前即观察到三家进程。
    tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    let calls = platform.started();
    assert_eq!(calls.len(), 3, "开关本身应立即唤醒并去重");
    let args: Vec<_> = calls
        .iter()
        .map(|process| process.arguments().unwrap().join(" "))
        .collect();
    assert!(args.iter().any(|args| args.starts_with("app-server")));
    assert!(args.iter().any(|args| args.contains("/usage")));
    assert!(args.iter().any(|args| args.contains("stream-json")));
    runtime.scheduler().wait_quota_round().await;
    assert_eq!(platform.started().len(), 3);
    tokio::time::sleep(std::time::Duration::from_secs(600)).await;
    assert!(platform.started().len() >= 6, "继续原间隔和失败退避");
    runtime.set_quota_fetch_enabled(false);
    runtime.scheduler().wait_quota_round().await;
    let before = platform.started().len();
    runtime.refresh().await;
    assert_eq!(platform.started().len(), before);
    assert_eq!(total(), 170);
    assembly.stop().await;
}
