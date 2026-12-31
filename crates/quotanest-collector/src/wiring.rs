//! 装配：把 server 包里的端口实现（平台、时钟、存储、adapter、出口）交给 core
//! 的 [`Runtime`]。这里只有接线，没有业务逻辑——判定全在 core 里做一次。
//!
//! 三点要知道的：
//!
//! 1. 选项收在 [`AssembleOptions`] 里，不摊成一长串参数。
//! 2. 另有一个注入版 [`assemble_collector_with`]，把「平台与时钟从哪来」提到参数上——
//!    否则装配直接取宿主平台和系统时钟，一条用例都写不了。
//!    `tests/wiring.rs` 用一个指向临时目录的 `HOME` 装一整套出来验证接线。
//! 3. **坏存档的处置在 store 自己那一层**：改名留尸体、起空库、记下理由，
//!    装配这里只把 [`SqliteStore::load_warning`] 与 [`SqliteStore::backup_path`]
//!    组装成 [`CorruptArchive`] 交给守护进程去打日志。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::TimeDelta;
use quotanest_core::application::{Runtime, RuntimeConfig};
use quotanest_core::ports::{Clock, Outlet, Platform, PortError, PortResult, Store};
use quotanest_protocol::messages::Protocol;

use crate::agents::registry::all_adapters;
use crate::config::CollectorConfig;
use crate::outlets::lan::outlet::LanOutlet;
use crate::platform::{HostPlatform, system_clock};
use crate::store::sqlite_store::{SqliteStore, SqliteStoreOptions, StoreError};

/// 各家 adapter 声明的默认窗口 id 合在一起，交给 core 的摘要计算作优先级；
/// 宿主从这里取，不在自己那边抄一遍 id。
pub fn default_window_ids() -> Vec<&'static str> {
    [
        crate::agents::claude::DEFAULT_WINDOW_IDS,
        crate::agents::codex::DEFAULT_WINDOW_IDS,
        crate::agents::antigravity::DEFAULT_WINDOW_IDS,
        crate::agents::gemini_app::DEFAULT_WINDOW_IDS,
        crate::agents::google_ai_ultra::DEFAULT_WINDOW_IDS,
        crate::agents::copilot::DEFAULT_WINDOW_IDS,
        crate::agents::cursor::DEFAULT_WINDOW_IDS,
        crate::agents::opencode::DEFAULT_WINDOW_IDS,
        crate::agents::community::quotas::DEEPSEEK_WINDOW_IDS,
        crate::agents::community::quotas::KIMI_WINDOW_IDS,
        crate::agents::community::quotas::GLM_WINDOW_IDS,
    ]
    .concat()
}

/// 装配一套主客户端要的选项。
///
/// [`AssembleOptions::server_name`] 展示给客户端看（守护进程缺省取主机名）；
/// [`AssembleOptions::port`] 传 0 表示让内核分配端口，实际绑定到哪个看
/// [`CollectorAssembly::bound_port`]；[`AssembleOptions::discovery`] 决定要不要在局域网上
/// 广播发现信标；[`AssembleOptions::history`] 是只关心多久以内的记录；
/// [`AssembleOptions::extra_outlets`] 接在局域网出口后面，守护进程用它挂上只打印到
/// 终端的出口。
pub struct AssembleOptions {
    /// 配置文件里那三个跨重启稳定的值。
    pub config: CollectorConfig,
    /// 主客户端名称。
    pub server_name: String,
    /// 监听端口；0 表示由内核分配。
    ///
    /// 类型是 `u32` 而不是 `u16`：`--port 99999` 要能原样传到局域网出口、
    /// 由它报「不是合法端口号」。端口范围的判定只此一处，这里不抢着做——
    /// 用 `u16` 的话越界值会在更早的地方变成一条含义不同的错误。
    pub port: u32,
    /// 要不要广播发现信标。
    pub discovery: bool,
    /// 会话与报告的窗口。采集不看它，账本收全部历史。
    pub history: TimeDelta,
    /// 接在局域网出口后面的额外出口。
    pub extra_outlets: Vec<Arc<dyn Outlet>>,
    /// 启动时禁用的厂商 id 集合；空集表示检测到即自动启用。
    pub disabled_agents: BTreeSet<String>,
}

impl AssembleOptions {
    /// 身份与名称必填，其余取守护进程的缺省：默认端口、开发现、保留 24 小时、
    /// 不挂额外出口。
    pub fn new(config: CollectorConfig, server_name: impl Into<String>) -> Self {
        Self {
            config,
            server_name: server_name.into(),
            port: u32::from(Protocol::DEFAULT_PORT),
            discovery: true,
            history: TimeDelta::hours(24),
            extra_outlets: Vec::new(),
            disabled_agents: BTreeSet::new(),
        }
    }
}

/// 装配失败的原因。都发生在守护进程真正跑起来之前。
#[derive(Debug)]
pub enum AssembleError {
    /// 平台端口构造不出来，眼下只有「主目录环境变量缺失」一种。
    Platform(PortError),
    /// 存档打不开。默认的 [`crate::store::sqlite_store::OnCorrupt::Discard`] 下
    /// 坏内容会被改名留档而不是报错；建不了库、改不动名、版本过新、旧版本迁移失败
    /// 走到这里，宿主打日志并报起不来。
    Store(StoreError),
}

impl fmt::Display for AssembleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Platform(error) => write!(f, "平台不可用：{error}"),
            Self::Store(error) => write!(f, "存档打不开：{error}"),
        }
    }
}

impl std::error::Error for AssembleError {}

impl From<PortError> for AssembleError {
    fn from(error: PortError) -> Self {
        Self::Platform(error)
    }
}

impl From<StoreError> for AssembleError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// 载入时存档不对劲：理由，以及旧文件被改名到了哪里。
///
/// 两种情况共用它：sqlite 损坏被改名留档，以及旧 `store.json` 导入之后被改名留档。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorruptArchive {
    /// [`SqliteStore::load_warning`] 记下的理由。
    pub detail: String,
    /// 旧文件被改名到了哪里；没改过名（例如导入失败、JSON 留在原处）时是 `None`。
    pub backup: Option<PathBuf>,
}

/// 按 [`AssembleOptions`] 装出一个可以直接 [`CollectorAssembly::start`] 的主客户端。
///
/// 平台取宿主机，时钟取系统时钟，存档落在 `<appData>/store.sqlite`。
pub async fn assemble_collector(
    options: AssembleOptions,
) -> Result<CollectorAssembly, AssembleError> {
    let platform: Arc<dyn Platform> = Arc::new(HostPlatform::host(None)?);
    let clock: Arc<dyn Clock> = Arc::new(system_clock());
    assemble_collector_with(options, platform, clock).await
}

/// 平台与时钟由调用方给的装配。存档路径仍然是这套平台算出来的
/// `<appData>/store.sqlite`——「存档放哪」是装配的一部分，不接出去当参数。
pub async fn assemble_collector_with(
    options: AssembleOptions,
    platform: Arc<dyn Platform>,
    clock: Arc<dyn Clock>,
) -> Result<CollectorAssembly, AssembleError> {
    let store_path = PathBuf::from(SqliteStore::default_path(platform.paths()));
    // `SqliteStore::open` 是同步的（rusqlite 也是同步的），不必套 spawn_blocking：
    // 这一步发生在守护进程起跑之前，还没有别的任务在跑。
    let store = Arc::new(SqliteStore::open(SqliteStoreOptions::new(
        store_path,
        Arc::clone(&clock),
    ))?);

    // 存档坏掉时 store 自己改名留尸体再起空库：守护进程不能因为一个坏掉的存档
    // 起不来，但「起空库」的实际含义是**静默抹掉整份账本**，所以这条理由必须
    // 一路传到守护进程的 stderr 上去。
    let corrupt = store.load_warning().map(|detail| CorruptArchive {
        detail: detail.to_string(),
        backup: store.backup_path().map(Path::to_path_buf),
    });
    let imported = store.imported_from().map(Path::to_path_buf);

    let lan = Arc::new(LanOutlet::with_store(Arc::clone(&store)));
    let mut outlets: Vec<Arc<dyn Outlet>> = vec![Arc::clone(&lan) as Arc<dyn Outlet>];
    outlets.extend(options.extra_outlets);

    let runtime = Runtime::new(
        RuntimeConfig {
            history: options.history,
            disabled_agents: options.disabled_agents,
            // 出口私有配置一律是字符串。LanOutlet 只认精确的 'false' 为关闭。
            outlet_config: BTreeMap::from([(
                lan.id().to_string(),
                BTreeMap::from([
                    ("port".to_string(), options.port.to_string()),
                    (
                        "discovery".to_string(),
                        if options.discovery { "true" } else { "false" }.to_string(),
                    ),
                ]),
            )]),
            ..RuntimeConfig::new(
                options.config.server_id,
                options.server_name,
                options.config.token,
                options.config.secret,
            )
        },
        platform,
        Arc::clone(&store) as Arc<dyn Store>,
        Arc::clone(&clock),
        all_adapters(clock),
        outlets,
    );
    Ok(CollectorAssembly {
        runtime,
        store,
        lan,
        corrupt,
        imported,
    })
}

/// [`assemble_collector`] 装出来的一套部件：启停走这里，别绕过去直接动 [`Runtime`]。
pub struct CollectorAssembly {
    runtime: Runtime,
    store: Arc<SqliteStore>,
    lan: Arc<LanOutlet>,
    corrupt: Option<CorruptArchive>,
    imported: Option<PathBuf>,
}

impl CollectorAssembly {
    /// core 的运行时，持有 Registry、Scheduler 和全部出口。
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// 落盘的存储实现。写方法返回即已提交，停机时不必再做什么。
    pub fn store(&self) -> &Arc<SqliteStore> {
        &self.store
    }

    /// 局域网出口，守护进程从它拿实际端口和连接数。
    pub fn lan(&self) -> &Arc<LanOutlet> {
        &self.lan
    }

    /// 存档载入时的现场：出了什么事、旧文件改名到哪。一切正常时是 `None`。
    ///
    /// 守护进程应当把它打到 stderr——这一行是「为什么账本忽然空了」的唯一线索。
    pub fn corrupt_archive(&self) -> Option<&CorruptArchive> {
        self.corrupt.as_ref()
    }

    /// 启动时若从旧 `store.json` 成功导入过，指向它被改名到的路径；没有旧存档、
    /// 或没能导入成功时是 `None`。
    ///
    /// 守护进程应当把它打到 stderr——这是「账本从哪继承来的」唯一线索。
    /// 它与 [`CollectorAssembly::corrupt_archive`] 可能同时出现：导入时桶与事件对不上
    /// 这类良性警告也走 `load_warning`，那时前者说「从哪来」，后者说「来的时候有什么问题」。
    pub fn imported_archive(&self) -> Option<&Path> {
        self.imported.as_deref()
    }

    /// 存档最近一次非致命警告的摘要；一切正常时是 `None`。
    ///
    /// 只有桶减到负数、留档报告解不出 JSON 这两类；SQL 失败按 `Store` 端口契约 panic，
    /// 不出现在这里。等守护进程按节奏轮询打印。
    pub fn store_error(&self) -> Option<String> {
        self.store.last_error()
    }

    /// 实际绑定到的端口；[`CollectorAssembly::start`] 之前（和 `stop` 之后）为 `None`。
    pub fn bound_port(&self) -> Option<u16> {
        self.lan.bound_port()
    }

    /// 启动运行时。某个出口起不来就整体起不来，错误原样返回。
    pub async fn start(&self) -> PortResult<()> {
        self.runtime.start().await
    }

    /// 停运行时。存档不必收尾：[`SqliteStore`] 的每个端口方法都是一个事务，
    /// 方法返回时已经提交，最后一轮采集不会挂在任何定时器上。
    pub async fn stop(&self) {
        self.runtime.stop().await;
    }
}
