//! `Store` 端口的落盘实现：`<appData>/store.sqlite`，八张表，见 docs/09。
//!
//! 五点形状：
//!
//! - **没有缓存、没有去抖、没有保留期。** 端口方法是同步的，`rusqlite` 也是同步的，
//!   一个方法一个事务，方法返回即已提交；所以也没有 `flush`，停机路径不必做任何事。
//! - **时间一律是微秒 epoch 整数列**（docs/06「身份标识不许依赖展示格式」）。
//!   写用 [`DateTime::timestamp_micros`]，读用 `DateTime::from_timestamp_micros`；
//!   存档里不出现任何格式化时间。
//! - **账本语义由端口文档定义**（`(vendor, key)` 幂等、同键不同值走增量、
//!   桶键 `(15 分钟 UTC 起点, vendor, model)`、`forget_source` 按来源集合精确减回去、
//!   桶恒等于其事件之和），与 core 的 `MemoryStore` 一字不差。来源集合在
//!   `usage_event_source`，与事件同一事务写。桶的减法用
//!   `saturating_sub`：存档被外部改坏时宁可算少也不能让守护进程启动即崩；
//!   减出负数时把桶键记进 [`SqliteStore::last_error`]，不是悄悄吞掉。
//! - **`Connection` 放 [`Mutex`]**：两条线共用一个句柄，锁里没有 `await`。
//!   锁中毒用 `into_inner` 接着用——坏一次不能让守护进程从此写不了。
//! - **SQL 失败按 `Store` 端口契约 panic**：端口方法不返回 `Result`，出错时整个事务回滚
//!   （不变量不会被写成半截），随后 panic，由应用层在任务边界兜住。偏移因此不会推进，
//!   下一轮重读同一段字节。只有 [`SqliteStore::open`] 用 [`StoreError`] 表达失败，
//!   那时还在 `main` 里。
//! - **文件权限收紧到 0600**：每次打开都收一遍，账本整份都不该被同机其他用户读到。
//!   新建的 `-wal` / `-shm` 由 SQLite 按主库当时的权限创建，所以在建连接之后、写
//!   `journal_mode` 之前收紧；上次没干净关闭留下的那两个文件要单独再收一次。
//!   收不紧只记进 [`SqliteStore::load_warning`]，不拦启动。
//!
//! 旧的 `store.json` 只剩一条路：**首次打开时一次性导入**，见
//! [`SqliteStore::open`]。导入成功后它被改名留档，此后再不读、再不写。
//! v1 存档（`usage_event` 主键 `(source, key)`）打开时一个事务迁移到 v2，见 `migrate_from_v1`；
//! v2 存档再一个事务迁到 v3（`source_offset` 加 `identity`、`state` 两列），见 `migrate_from_v2`。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaSample, UsageEvent};
use quotanest_core::ports::{Clock, PlatformPaths, ReadOffset, Store};
use quotanest_protocol::models::{TokenBucket, UsageReport};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::json_archive::{JSON_FILE_NAME, ParsedArchive, parse_archive};
use crate::platform::restrict_to_owner;

// ==================================================================== 错误

/// [`SqliteStore::open`] 会失败的五种方式。
///
/// `Store` 端口本身不返回 `Result`，所以错误只出现在构造期——那时还在 `main` 里，
/// 调用方可以选择不让守护进程起来。
#[derive(Debug)]
pub enum StoreError {
    /// 建目录、改名尸体之类的文件系统操作失败。
    Write {
        /// 出事的路径。
        path: PathBuf,
        /// 底层的 IO 错误。
        source: io::Error,
    },
    /// 打开、读取或初始化数据库失败；原存档保留。
    Sqlite {
        /// 存档路径。
        path: PathBuf,
        /// 底层的 SQLite 错误。
        source: rusqlite::Error,
    },
    /// 存档打不开或 `integrity_check` 不过。只有 [`OnCorrupt::Fail`] 才会走到这里；
    /// 默认的 [`OnCorrupt::Discard`] 把它记进 [`SqliteStore::load_warning`]。
    Corrupt {
        /// 存档路径。
        path: PathBuf,
        /// 哪里不合格，例如「file is not a database」。
        detail: String,
    },
    /// 存档的 `user_version` 比本版本支持的更新——多半是更新版本的 `quotanest`
    /// 写下的存档。**不看 `on_corrupt`、不改名**：这份数据本版本看不懂，
    /// 但改名或丢弃会连带丢掉未来版本用得着的东西，所以一律直接报错退出。
    TooNew {
        /// 存档路径。
        path: PathBuf,
        /// 存档里的 `user_version`。
        found: i64,
        /// 本版本认得的 `user_version`。
        supported: i64,
    },
    /// 旧版本存档的迁移事务失败。**不是损坏**：不看 `on_corrupt`、不改名、不起空库——
    /// 事务整体回滚，原文件仍是完整的旧版本，下次启动再试。装配方打日志并报起不来。
    MigrationFailed {
        /// 存档路径。
        path: PathBuf,
        /// 迁移哪一步失败。
        detail: String,
    },
}

impl StoreError {
    fn write(path: &Path, source: io::Error) -> Self {
        Self::Write {
            path: path.to_path_buf(),
            source,
        }
    }

    fn sqlite(path: &Path, source: rusqlite::Error) -> Self {
        Self::Sqlite {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Write { path, source } => {
                write!(f, "store 文件操作失败：{}（{source}）", path.display())
            }
            Self::Sqlite { path, source } => {
                write!(f, "store 数据库操作失败：{}（{source}）", path.display())
            }
            Self::Corrupt { path, detail } => {
                write!(f, "store 存档损坏：{}（{detail}）", path.display())
            }
            Self::TooNew {
                path,
                found,
                supported,
            } => write!(
                f,
                "store 存档版本 {found} 比本版本支持的 {supported} 新：{}（可能是更新版本的 quotanest 写下的，本版本拒绝改名或丢弃）",
                path.display()
            ),
            Self::MigrationFailed { path, detail } => write!(
                f,
                "store 存档迁移失败：{}（{detail}；原文件未改动，下次启动再试）",
                path.display()
            ),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Write { source, .. } => Some(source),
            Self::Sqlite { source, .. } => Some(source),
            Self::Corrupt { .. } | Self::TooNew { .. } | Self::MigrationFailed { .. } => None,
        }
    }
}

/// 存档文件坏掉时怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnCorrupt {
    /// 默认：把坏文件（连同 `-wal`、`-shm`）改名留档，起一个空库继续跑——
    /// 守护进程不能因为一个坏掉的存档起不来。改到哪里看
    /// [`SqliteStore::backup_path`]，理由看 [`SqliteStore::load_warning`]，
    /// **装配方必须把它打到日志上**，否则「整份账本忽然空了」就没有任何线索。
    #[default]
    Discard,
    /// 构造期就把损坏报成 [`StoreError::Corrupt`]。
    Fail,
}

// ==================================================================== 构造参数

/// [`SqliteStore::open`] 的参数。**没有去抖，也没有保留期**——那两样是 JSON 时代的东西。
pub struct SqliteStoreOptions {
    /// 存档路径。
    pub path: PathBuf,
    /// 时钟：改名尸体时的时间戳从它取，不读墙钟。
    pub clock: Arc<dyn Clock>,
    /// 存档坏掉时的处置方式。
    pub on_corrupt: OnCorrupt,
}

impl SqliteStoreOptions {
    /// 路径与时钟必填，损坏处置取默认的 [`OnCorrupt::Discard`]。
    pub fn new(path: impl Into<PathBuf>, clock: Arc<dyn Clock>) -> Self {
        Self {
            path: path.into(),
            clock,
            on_corrupt: OnCorrupt::Discard,
        }
    }

    /// 改存档坏掉时的处置方式。
    #[must_use]
    pub fn on_corrupt(mut self, on_corrupt: OnCorrupt) -> Self {
        self.on_corrupt = on_corrupt;
        self
    }
}

// ==================================================================== 建表

/// 八张表与三个索引。**列名、主键、索引照 docs/09**，改了就读不回已有存档。
/// `usage_event` 以 `(vendor, key)` 为主键，同一次响应只有一行；持有它的文件在
/// `usage_event_source`，撤回按它的 `source` 索引查。
///
/// 所有时间列都是 `INTEGER` 微秒 epoch；token 计数是整数，从不取近似。
const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS source_offset (
    path        TEXT PRIMARY KEY,
    bytes       INTEGER NOT NULL,
    size        INTEGER,
    modified_us INTEGER,
    identity    INTEGER,
    state       TEXT
);
CREATE TABLE IF NOT EXISTS usage_event (
    source      TEXT NOT NULL,
    key         TEXT NOT NULL,
    session_id  TEXT,
    at_us       INTEGER NOT NULL,
    vendor      TEXT NOT NULL,
    model       TEXT NOT NULL,
    input       INTEGER NOT NULL,
    output      INTEGER NOT NULL,
    cache_read  INTEGER NOT NULL,
    cache_write INTEGER NOT NULL,
    PRIMARY KEY (vendor, key)
);
CREATE INDEX IF NOT EXISTS usage_event_by_session ON usage_event (session_id, at_us);
CREATE INDEX IF NOT EXISTS usage_event_by_at      ON usage_event (at_us);
CREATE TABLE IF NOT EXISTS usage_event_source (
    vendor TEXT NOT NULL,
    key    TEXT NOT NULL,
    source TEXT NOT NULL,
    PRIMARY KEY (vendor, key, source)
);
CREATE INDEX IF NOT EXISTS usage_event_source_by_source ON usage_event_source (source);
CREATE TABLE IF NOT EXISTS usage_bucket (
    start_us    INTEGER NOT NULL,
    vendor      TEXT NOT NULL,
    model       TEXT NOT NULL,
    input       INTEGER NOT NULL,
    output      INTEGER NOT NULL,
    cache_read  INTEGER NOT NULL,
    cache_write INTEGER NOT NULL,
    PRIMARY KEY (start_us, vendor, model)
);
CREATE TABLE IF NOT EXISTS quota_sample (
    window_id      TEXT NOT NULL,
    vendor         TEXT NOT NULL,
    observed_at_us INTEGER NOT NULL,
    remaining_pct  REAL NOT NULL,
    reset_at_us    INTEGER,
    PRIMARY KEY (window_id, observed_at_us)
);
CREATE TABLE IF NOT EXISTS announced (
    key TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS retained_report (
    id              INTEGER PRIMARY KEY,
    generated_at_us INTEGER NOT NULL,
    body            TEXT NOT NULL
);
";

// ==================================================================== SqliteStore

/// [`Store`] 的 SQLite 实现。
pub struct SqliteStore {
    path: PathBuf,
    conn: Mutex<Connection>,
    /// 载入时丢掉存档、或导入时发现不一致的理由；一切正常就是 `None`。
    load_warning: Option<String>,
    /// 存档损坏、被改名留档到了哪里；与导入无关，**不含导入时旧 JSON 的改名去处**
    /// （那个在 [`SqliteStore::imported`]）。
    backup: Option<PathBuf>,
    /// 首次打开时若从旧 `store.json` 导入成功，它被改名到了哪里；
    /// 没有旧存档、或导入没成功（半成品已清掉、JSON 原地不动）时是 `None`。
    imported: Option<PathBuf>,
    /// 最近一次非致命警告：桶减到负数、`retained_report` 解不出 JSON。
    /// SQL 失败不走这里——那按端口契约 panic。
    last_error: Mutex<Option<String>>,
    /// 存档修订号的进程内计数部分：`forget_source` 与一次性导入 store.json 每成功提交
    /// 一次事务就加一，`record_usage` 只在批内有事件被插入或改写时加一，进程重启归零。只反映本连接自己的写入；
    /// 别的进程往同一份存档写，这个数不会动，要靠 [`SqliteStore::usage_revision`]
    /// 读取时叠加的 `PRAGMA data_version` 补上。不进 `Store` 端口、不进线协议——
    /// 只给上层（`usage_history` 命令）判断历史用量要不要重新读取。
    usage_revision: AtomicU64,
    instance: u128,
    rewrite_epoch: AtomicU64,
}

impl SqliteStore {
    /// 默认文件名。
    pub const FILE_NAME: &'static str = "store.sqlite";

    /// 存档格式版本，同时写进 `PRAGMA user_version` 与 `meta.schema_version`。
    pub const SCHEMA_VERSION: i64 = 3;

    /// 存档在某个平台上的默认位置：`<appData>/store.sqlite`。
    pub fn default_path(paths: &dyn PlatformPaths) -> String {
        paths.join(&[paths.app_data(), Self::FILE_NAME])
    }

    /// 打开（必要时新建）`options.path` 上的存档。同步，不需要运行时。
    ///
    /// 四条路：
    ///
    /// 1. **文件已在，版本能认得**：验一遍 `integrity_check`。不过就按
    ///    [`SqliteStoreOptions::on_corrupt`] 处置。旧版本逐步迁移，每步一个事务：
    ///    `user_version == 1` 先到 v2（`migrate_from_v1`），v2 再到 v3（`migrate_from_v2`）；
    ///    某步失败那一步回滚，**不按损坏处置**：不看 `on_corrupt`、
    ///    不改名，直接返回 [`StoreError::MigrationFailed`]，原文件留着下次再试。此时同目录的
    ///    `store.json` 不读也不改名——只认 sqlite。
    /// 2. **文件已在，`user_version` 比本版本新**：不看 `on_corrupt`、不改名，
    ///    直接返回 [`StoreError::TooNew`]——那是别的版本写下的存档，删了或改名
    ///    都会丢掉这个版本看不懂、但未来版本用得着的数据。
    /// 3. **文件不在，同目录有 `store.json`**：起空库，一个事务把六张表导进去，
    ///    提交后把 JSON 改名成 `store.json.imported-<微秒 epoch>` 留档
    ///    （去处记在 [`SqliteStore::imported_from`]，与损坏改名分开记账）。
    ///    事件走 v2 的写路径：`c:` / `n:` 旧键先带上路径（`with_path`），再按
    ///    `record_usage` 的规则记账，跨文件的复制品只算一次。
    ///    **桶不信 JSON，从导入的事件重算**（两者不一致只记一句警告，不算失败）。
    ///    在独立暂存库中导入；成功后发布正式库。失败返回错误，JSON 原地保留，
    ///    不创建正式库，下次启动自动重试。
    /// 4. **两者都不在**：起空库。
    pub fn open(options: SqliteStoreOptions) -> Result<Self, StoreError> {
        let SqliteStoreOptions {
            path,
            clock,
            on_corrupt,
        } = options;
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|error| StoreError::write(&path, error))?;
        }

        let mut warnings: Vec<String> = Vec::new();
        let mut backup: Option<PathBuf> = None;
        let mut imported: Option<PathBuf> = None;
        let mut migrated = false;

        let conn = if path.exists() {
            // 已经在的存档每次打开都收紧一遍：按老版本默认权限建出来的 0644 下次启动就修好。
            // 在建连接之前收，`prepare` 写 `journal_mode = WAL` 建出的 `-wal` 才会继承 0600；
            // 上次没干净关闭留下的 `-wal` / `-shm` SQLite 不会替它们改权限，所以也各收一次。
            // 收不紧（文件属别的用户之类）只记警告：令牌可读远好过守护进程起不来。
            for file in [
                path.clone(),
                with_suffix(&path, "-wal"),
                with_suffix(&path, "-shm"),
            ] {
                if file.exists()
                    && let Err(error) = restrict_to_owner(&file)
                {
                    warnings.push(format!("收紧 {} 的权限失败：{error}", file.display()));
                }
            }
            match open_existing(&path) {
                Ok((conn, from_v1)) => {
                    migrated = from_v1;
                    conn
                }
                Err(ExistingOpenError::TooNew { found, supported }) => {
                    return Err(StoreError::TooNew {
                        path,
                        found,
                        supported,
                    });
                }
                Err(ExistingOpenError::Operational(error)) => {
                    return Err(StoreError::sqlite(&path, error));
                }
                Err(ExistingOpenError::MigrationFailed(detail)) => {
                    return Err(StoreError::MigrationFailed { path, detail });
                }
                Err(ExistingOpenError::Corrupt(detail)) => match on_corrupt {
                    OnCorrupt::Fail => return Err(StoreError::Corrupt { path, detail }),
                    OnCorrupt::Discard => {
                        let target = quarantine(&path, ".corrupt-", clock.now())
                            .map_err(|error| StoreError::write(&path, error))?;
                        warnings.push(format!(
                            "存档损坏（{detail}），已改名为 {}，账本从空开始",
                            target.display()
                        ));
                        backup = Some(target);
                        create_fresh(&path)?
                    }
                },
            }
        } else {
            let json = path.with_file_name(JSON_FILE_NAME);
            if json.exists() {
                let (conn, notes) = import_legacy(&path, &json)?;
                warnings.extend(notes);
                let target = quarantine(&json, ".imported-", clock.now())
                    .map_err(|error| StoreError::write(&json, error))?;
                imported = Some(target);
                conn
            } else {
                create_fresh(&path)?
            }
        };

        // 导入或迁移成功也是一次成功提交：修订号从 1 起，而不是 0——下游按「修订号变了
        // 就重读」判断，两者都紧跟在装配之后发生，前端还没来得及记下任何修订号，
        // 这里给不给都不影响首次读取，但语义上它们确实改动了账本。
        let usage_revision = AtomicU64::new(u64::from(imported.is_some() || migrated));

        Ok(Self {
            path,
            conn: Mutex::new(conn),
            load_warning: (!warnings.is_empty()).then(|| warnings.join("；")),
            backup,
            imported,
            last_error: Mutex::new(None),
            usage_revision,
            rewrite_epoch: AtomicU64::new(0),
            instance: {
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).expect("操作系统随机源不可用");
                u128::from_le_bytes(bytes)
            },
        })
    }

    /// 存档路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 载入时丢掉存档、或导入时发现不一致的理由；一切正常就是 `None`。
    pub fn load_warning(&self) -> Option<&str> {
        self.load_warning.as_deref()
    }

    /// 存档损坏时把坏文件改名到了哪里；没坏过就是 `None`。
    /// 导入旧 `store.json` 的改名去处不在这里，看 [`SqliteStore::imported_from`]。
    pub fn backup_path(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    /// 首次打开时若从旧 `store.json` 导入成功，指向它被改名到的
    /// `store.json.imported-<微秒 epoch>`；没有旧存档、或没能导入成功时是 `None`。
    pub fn imported_from(&self) -> Option<&Path> {
        self.imported.as_deref()
    }

    /// 最近一次非致命警告；装配方可以把它打到日志上。见字段文档。
    pub fn last_error(&self) -> Option<String> {
        self.guarded(&self.last_error).clone()
    }

    /// 存档修订号：一个相等性令牌，只用来比较「和上次比有没有变」，格式对调用方
    /// 不透明，不排序、不做算术。拼法是 `"<data_version>.<计数>"`——本连接当前的
    /// `PRAGMA data_version` 与进程内计数各自成段，不移位、不做位运算。计数只在
    /// 本连接自己提交事务时前进；`data_version` 只在**别的**连接改过这份文件后，
    /// 本连接才会看到它变化——两者拼起来，不管是本进程还是别的进程写的，账本一变
    /// 这个令牌就变。上层（`usage_history` 命令）拿它判断是否需要重读桶：同一个
    /// 令牌就不用再读。
    ///
    /// 拼成字符串令牌而不是一个数：JS 只有 53 位有效整数，`data_version` 一旦
    /// 超出 2^21 就可能在 `number` 序列化时被取整，把一次真实变化误判成未变化。
    /// 字符串没有这个上限。
    ///
    /// 单进程场景开销只是一次 `PRAGMA` 读，走的是既有的连接锁（[`Self::guarded`]），
    /// 不新开连接。
    pub fn usage_revision(&self) -> String {
        let counter = self.usage_revision.load(Ordering::Acquire);
        let data_version: i64 = self.read("data_version", |conn| {
            conn.query_row("PRAGMA data_version", [], |row| row.get(0))
        });
        format!("{data_version}.{counter}")
    }

    /// 测试钩子：账本里现存的全部事件，按 `(vendor, key)` 升序。
    pub fn usage_events(&self) -> Vec<UsageEvent> {
        self.read("usage_events", |conn| {
            select_events(conn, "usage_event ORDER BY vendor, key")
        })
    }

    /// 有界读取已去重的账本事件，供本机速度估算与年度汇总只读聚合。
    pub fn usage_events_between(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Vec<UsageEvent> {
        self.read("usage_events_between", |conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {EVENT_COLUMNS} FROM usage_event WHERE at_us >= ?1 AND at_us < ?2 ORDER BY at_us"
            ))?;
            statement
                .query_map(params![start.timestamp_micros(), end.timestamp_micros()], event_from_row)?
                .collect()
        })
    }

    /// 进程内计数重启时会复位，跨设备缓存需要额外区分每次打开的账本。
    pub fn snapshot_revision(&self) -> String {
        format!("{:032x}:{}", self.instance, self.usage_revision())
    }

    /// 纯追加保持不变。改写、撤回、另一个连接写入及重启使旧游标失效。
    pub fn append_generation(&self) -> String {
        self.read("append_generation", |conn| {
            let version: i64 = conn.query_row("PRAGMA data_version", [], |row| row.get(0))?;
            Ok(format!(
                "{:032x}:{version}:{}",
                self.instance,
                self.rewrite_epoch.load(Ordering::Acquire)
            ))
        })
    }

    pub fn usage_event_count(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> u64 {
        self.read("usage_event_count", |conn| {
            conn.query_row(
                "SELECT count(*) FROM usage_event WHERE at_us >= ?1 AND at_us < ?2",
                params![start.timestamp_micros(), end.timestamp_micros()],
                |row| row.get::<_, i64>(0).map(|n| n as u64),
            )
        })
    }

    /// rowid 仅在当前修订内用于翻页，允许同一微秒出现任意多条记录。
    pub fn usage_page(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        after: i64,
        limit: u32,
    ) -> Vec<(i64, UsageEvent)> {
        self.read("usage_page", |conn| {
            let mut statement = conn.prepare(&format!(
                "SELECT {EVENT_COLUMNS}, rowid AS cursor FROM usage_event NOT INDEXED WHERE rowid > ?1 AND at_us >= ?2 AND at_us < ?3 ORDER BY rowid LIMIT ?4"
            ))?;
            statement.query_map(params![after,start.timestamp_micros(),end.timestamp_micros(),limit], |row| Ok((row.get("cursor")?,event_from_row(row)?)))?.collect()
        })
    }

    /// 账本事件的时间跨度（最早与最晚事件 UTC 时间），用于确定可选统计年份。
    pub fn usage_time_bounds(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        self.read("usage_time_bounds", |conn| {
            conn.query_row(
                "SELECT (SELECT MIN(at_us) FROM usage_event), (SELECT MAX(at_us) FROM usage_event)",
                [],
                |row| {
                    let min: Option<i64> = row.get(0)?;
                    let max: Option<i64> = row.get(1)?;
                    Ok(min.zip(max).and_then(|(lo, hi)| {
                        DateTime::from_timestamp_micros(lo).zip(DateTime::from_timestamp_micros(hi))
                    }))
                },
            )
        })
    }

    // ------------------------------------------------------------ 内部工具

    /// 取一把不怕中毒的锁：坏过一次也要接着用，守护进程不能从此写不了。
    fn guarded<'a, T>(&self, lock: &'a Mutex<T>) -> MutexGuard<'a, T> {
        lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 读：直接查，不开事务。SQL 失败按 `Store` 端口契约 panic，由应用层在任务边界兜住；
    /// 偏移因此不会推进，下一轮重读同一段字节。
    fn read<R>(&self, what: &str, job: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> R {
        let conn = self.guarded(&self.conn);
        match job(&conn) {
            Ok(value) => value,
            Err(error) => panic!("{what} 失败：{error}"),
        }
    }

    /// 写：一个方法一个事务。`IMMEDIATE` 是为了并发——两个句柄同时写时，
    /// 延迟事务在「读完再升级成写」那一刻拿不到锁，busy 处理器也救不回来。
    ///
    /// SQL 失败与 [`SqliteStore::read`] 同样处置：事务回滚后 panic。
    fn write<R>(&self, what: &str, job: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<R>) -> R {
        let mut conn = self.guarded(&self.conn);
        let outcome: rusqlite::Result<R> = (|| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let value = job(&tx)?;
            tx.commit()?;
            rusqlite::Result::Ok(value)
        })();
        match outcome {
            Ok(value) => value,
            Err(error) => panic!("{what} 失败：{error}"),
        }
    }

    /// 记一批「桶减到负数」的警告；SQL 本身没有出错，是非致命警告。
    fn note_underflow(&self, warnings: Vec<String>) {
        if !warnings.is_empty() {
            *self.guarded(&self.last_error) = Some(warnings.join("；"));
        }
    }
}

// ==================================================================== 端口实现

impl Store for SqliteStore {
    fn offset(&self, path: &str) -> Option<ReadOffset> {
        self.read("offset", |conn| {
            conn.query_row(
                "SELECT bytes, size, modified_us, identity, state FROM source_offset WHERE path = ?1",
                params![path],
                |row| {
                    Ok(ReadOffset {
                        bytes: count_from_sql(row.get(0)?),
                        size: row.get::<_, Option<i64>>(1)?.map(count_from_sql),
                        modified: row.get::<_, Option<i64>>(2)?.map(micros_to_time),
                        identity: row.get::<_, Option<i64>>(3)?.map(count_from_sql),
                        state: row.get(4)?,
                    })
                },
            )
            .optional()
        })
    }

    fn save_offset(&self, path: &str, offset: ReadOffset) {
        self.write("save_offset", |tx| insert_offset(tx, path, &offset));
    }

    fn append_quota_samples(&self, samples: &[QuotaSample]) {
        if samples.is_empty() {
            return;
        }
        self.write("append_quota_samples", |tx| {
            let mut statement = tx.prepare(
                "INSERT OR IGNORE INTO quota_sample
                     (window_id, vendor, observed_at_us, remaining_pct, reset_at_us)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for sample in samples {
                statement.execute(params![
                    sample.window_id,
                    sample.vendor,
                    sample.observed_at.timestamp_micros(),
                    sample.remaining_pct,
                    sample.reset_at.map(|time| time.timestamp_micros()),
                ])?;
            }
            Ok(())
        });
    }

    fn samples(&self, window_id: &str, since: DateTime<Utc>) -> Vec<QuotaSample> {
        self.read("samples", |conn| {
            let mut statement = conn.prepare(
                "SELECT window_id, vendor, remaining_pct, observed_at_us, reset_at_us
                 FROM quota_sample
                 WHERE window_id = ?1 AND observed_at_us >= ?2
                 ORDER BY observed_at_us",
            )?;
            let rows =
                statement.query_map(params![window_id, since.timestamp_micros()], |row| {
                    Ok(QuotaSample {
                        window_id: row.get(0)?,
                        vendor: row.get(1)?,
                        remaining_pct: row.get(2)?,
                        observed_at: micros_to_time(row.get(3)?),
                        reset_at: row.get::<_, Option<i64>>(4)?.map(micros_to_time),
                    })
                })?;
            rows.collect()
        })
    }

    fn announced(&self) -> BTreeSet<String> {
        self.read("announced", |conn| {
            let mut statement = conn.prepare("SELECT key FROM announced")?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect()
        })
    }

    fn mark_announced(&self, key: &str) {
        self.write("mark_announced", |tx| {
            tx.execute(
                "INSERT OR IGNORE INTO announced (key) VALUES (?1)",
                params![key],
            )
        });
    }

    fn prune_announced(&self, keep: &BTreeSet<String>) {
        self.write("prune_announced", |tx| {
            // 先读全量再逐条删：`NOT IN (…)` 会把 keep 的规模变成 SQL 变量数上限。
            let present: Vec<String> = {
                let mut statement = tx.prepare("SELECT key FROM announced")?;
                let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                rows.collect::<rusqlite::Result<Vec<String>>>()?
            };
            let mut delete = tx.prepare("DELETE FROM announced WHERE key = ?1")?;
            for key in present.iter().filter(|key| !keep.contains(*key)) {
                delete.execute(params![key])?;
            }
            Ok(())
        });
    }

    fn retained_report(&self) -> Option<UsageReport> {
        let body: Option<String> = self.read("retained_report", |conn| {
            conn.query_row("SELECT body FROM retained_report WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()
        });
        let body = body?;
        match serde_json::from_str(&body) {
            Ok(report) => Some(report),
            Err(error) => {
                // 自己写进去的是合法 JSON，走到这里只可能是文件被外部改过。
                *self.guarded(&self.last_error) =
                    Some(format!("retained_report 解不出来：{error}"));
                None
            }
        }
    }

    fn retain(&self, report: &UsageReport) {
        let body = serde_json::to_string(report).expect("报告是可序列化的纯数据");
        self.write("retain", |tx| {
            tx.execute(
                "INSERT OR REPLACE INTO retained_report (id, generated_at_us, body)
                 VALUES (1, ?1, ?2)",
                params![report.generated_at.timestamp_micros(), body],
            )
        });
    }

    fn record_usage(&self, events: &[UsageEvent]) {
        if events.is_empty() {
            // 没有事务可提交，修订号不动。
            return;
        }
        let (changed, underflow) = self.write("record_usage", |tx| {
            let mut changed = false;
            let mut underflow = Vec::new();
            for event in events {
                let recorded = record_one(tx, event)?;
                if recorded.rewritten {
                    self.rewrite_epoch.fetch_add(1, Ordering::AcqRel);
                }
                changed |= recorded.changed;
                underflow.extend(recorded.warning);
            }
            Ok((changed, underflow))
        });
        // 事务已提交（`write` 失败会 panic，走不到这里）。批内有事件被插入或改写，修订号
        // 加一；整批都没改动事件（原样重读、总和不更大的复制品）则桶也没动，修订号不动。
        if changed {
            self.usage_revision.fetch_add(1, Ordering::AcqRel);
        }
        self.note_underflow(underflow);
    }

    fn forget_source(&self, source: &str) {
        let underflow = self.write("forget_source", |tx| {
            self.rewrite_epoch.fetch_add(1,Ordering::AcqRel);
            let held: Vec<(String, String)> = {
                let mut statement =
                    tx.prepare("SELECT vendor, key FROM usage_event_source WHERE source = ?1")?;
                let rows =
                    statement.query_map(params![source], |row| Ok((row.get(0)?, row.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            tx.execute(
                "DELETE FROM usage_event_source WHERE source = ?1",
                params![source],
            )?;
            let mut underflow = Vec::new();
            for (vendor, key) in held {
                // 还被别的文件持有：事件与桶都不动。
                let still_held: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM usage_event_source WHERE vendor = ?1 AND key = ?2)",
                    params![vendor, key],
                    |row| row.get(0),
                )?;
                if still_held {
                    continue;
                }
                let Some(event) = read_event(tx, &vendor, &key)? else {
                    continue;
                };
                if let Some(warning) = apply_to_bucket(tx, &event, false)? {
                    underflow.push(warning);
                }
                tx.execute(
                    "DELETE FROM usage_event WHERE vendor = ?1 AND key = ?2",
                    params![vendor, key],
                )?;
            }
            Ok(underflow)
        });
        // 同上：事务成功提交就加一，即便这个来源本就没有事件。
        self.usage_revision.fetch_add(1, Ordering::AcqRel);
        self.note_underflow(underflow);
    }

    fn token_buckets(&self, since: DateTime<Utc>) -> Vec<TokenBucket> {
        self.read("token_buckets", |conn| {
            // 主键就是 (start_us, vendor, model)，顺序即端口要求的顺序。
            let mut statement = conn.prepare(
                "SELECT start_us, vendor, model, input, output, cache_read, cache_write
                 FROM usage_bucket
                 WHERE start_us >= ?1
                 ORDER BY start_us, vendor, model",
            )?;
            let rows = statement.query_map(params![since.timestamp_micros()], |row| {
                Ok(TokenBucket {
                    start: micros_to_time(row.get(0)?),
                    vendor: row.get(1)?,
                    model: row.get(2)?,
                    input: count_from_sql(row.get(3)?),
                    output: count_from_sql(row.get(4)?),
                    cache_read: count_from_sql(row.get(5)?),
                    cache_write: count_from_sql(row.get(6)?),
                })
            })?;
            rows.collect()
        })
    }

    fn token_buckets_between(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<TokenBucket> {
        self.read("token_buckets_between", |conn| {
            // 主键就是 (start_us, vendor, model)，顺序即端口要求的顺序。
            let mut statement = conn.prepare(
                "SELECT start_us, vendor, model, input, output, cache_read, cache_write
                 FROM usage_bucket
                 WHERE start_us >= ?1 AND start_us < ?2
                 ORDER BY start_us, vendor, model",
            )?;
            let rows = statement.query_map(
                params![start.timestamp_micros(), end.timestamp_micros()],
                |row| {
                    Ok(TokenBucket {
                        start: micros_to_time(row.get(0)?),
                        vendor: row.get(1)?,
                        model: row.get(2)?,
                        input: count_from_sql(row.get(3)?),
                        output: count_from_sql(row.get(4)?),
                        cache_read: count_from_sql(row.get(5)?),
                        cache_write: count_from_sql(row.get(6)?),
                    })
                },
            )?;
            rows.collect()
        })
    }
}

// ==================================================================== 账本

/// [`record_one`] 的结果：这一条有没有改动事件表，以及桶减出负数时的警告。
struct Recorded {
    changed: bool,
    rewritten: bool,
    warning: Option<String>,
}

/// 记一条事件，规则见 [`Store::record_usage`]：`source` 先进来源集合；没有同键事件就插入、
/// 加桶；新读到的一份四项总和不大于已有的就只补空的 `session_id`；更大则旧值出旧桶、
/// 新值进新桶，事件覆盖但 `source` 与 `session_id` 留首次读到的。
fn record_one(tx: &Transaction<'_>, event: &UsageEvent) -> rusqlite::Result<Recorded> {
    tx.execute(
        "INSERT OR IGNORE INTO usage_event_source (vendor, key, source) VALUES (?1, ?2, ?3)",
        params![event.vendor, event.key, event.source],
    )?;
    let Some(existing) = read_event(tx, &event.vendor, &event.key)? else {
        write_event(tx, event)?;
        apply_to_bucket(tx, event, true)?;
        return Ok(Recorded {
            rewritten: false,
            changed: true,
            warning: None,
        });
    };
    let session_id = existing.session_id.clone().or(event.session_id.clone());
    let updated = if event.total() > existing.total() {
        UsageEvent {
            source: existing.source.clone(),
            session_id,
            ..event.clone()
        }
    } else {
        UsageEvent {
            session_id,
            ..existing.clone()
        }
    };
    if updated == existing {
        return Ok(Recorded {
            rewritten: false,
            changed: false,
            warning: None,
        });
    }
    // 旧新未必是同一个桶（时间、模型可能变了），所以减与加分两步；只补了会话 id 时净额为零。
    let warning = apply_to_bucket(tx, &existing, false)?;
    write_event(tx, &updated)?;
    apply_to_bucket(tx, &updated, true)?;
    Ok(Recorded {
        rewritten: true,
        changed: true,
        warning,
    })
}

/// `usage_event` 的十列，顺序即 [`event_from_row`] 读的顺序。
const EVENT_COLUMNS: &str =
    "source, key, session_id, at_us, vendor, model, input, output, cache_read, cache_write";

fn event_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageEvent> {
    Ok(UsageEvent {
        source: row.get(0)?,
        key: row.get(1)?,
        session_id: row.get(2)?,
        at: micros_to_time(row.get(3)?),
        vendor: row.get(4)?,
        model: row.get(5)?,
        input: count_from_sql(row.get(6)?),
        output: count_from_sql(row.get(7)?),
        cache_read: count_from_sql(row.get(8)?),
        cache_write: count_from_sql(row.get(9)?),
    })
}

/// `SELECT <十列> FROM <from>` 读出的全部事件；`from` 可以带 `ORDER BY`。
fn select_events(conn: &Connection, from: &str) -> rusqlite::Result<Vec<UsageEvent>> {
    let mut statement = conn.prepare(&format!("SELECT {EVENT_COLUMNS} FROM {from}"))?;
    let rows = statement.query_map([], event_from_row)?;
    rows.collect()
}

/// 读一条事件；没有就是 `None`。
fn read_event(conn: &Connection, vendor: &str, key: &str) -> rusqlite::Result<Option<UsageEvent>> {
    conn.query_row(
        &format!("SELECT {EVENT_COLUMNS} FROM usage_event WHERE vendor = ?1 AND key = ?2"),
        params![vendor, key],
        event_from_row,
    )
    .optional()
}

/// 旧的文件局部键带上路径：`c:<ordinal>` → `c:<source>:<ordinal>`，
/// `n:<行偏移>` → `n:<source>:<行偏移>`；内容键 `m:`、`r:` 原样返回。
/// v1 迁移与旧 `store.json` 导入共用，形状与 adapter 今天给的键一致（docs/20「账本身份」）。
fn with_path(source: &str, key: &str) -> String {
    match key.split_at_checked(2) {
        Some((prefix @ ("c:" | "n:"), rest)) => format!("{prefix}{source}:{rest}"),
        _ => key.to_string(),
    }
}

/// 写一条事件，同 `(vendor, key)` 覆盖。
fn write_event(tx: &Transaction<'_>, event: &UsageEvent) -> rusqlite::Result<usize> {
    tx.execute(
        "INSERT OR REPLACE INTO usage_event
             (source, key, session_id, at_us, vendor, model,
              input, output, cache_read, cache_write)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            event.source,
            event.key,
            event.session_id,
            event.at.timestamp_micros(),
            event.vendor,
            event.model,
            count_to_sql(event.input),
            count_to_sql(event.output),
            count_to_sql(event.cache_read),
            count_to_sql(event.cache_write),
        ],
    )
}

/// 把一条事件加进（`add` 为真）或减出（为假）它所属的桶。
/// 桶键用 [`TokenBucket::period_start`] 对齐到 15 分钟的 UTC 起点。
///
/// 减法用 `saturating_sub`：正常情况下减掉的一定是之前加过的同一条事件，但存档是
/// 一个外部文件，被手改成「桶少于事件」时**不能让守护进程启动即崩**——算少一点
/// 也比起不来强。返回值不是 `()`：**减出负数时返回一句警告**（桶键 + 已按 0 处理），
/// 由调用方汇总进 [`SqliteStore::last_error`]，不再悄悄吞掉这个偏差。
/// 四个计数全为 0 的桶删掉：端口允许不返回全 0 的桶。
fn apply_to_bucket(
    tx: &Transaction<'_>,
    event: &UsageEvent,
    add: bool,
) -> rusqlite::Result<Option<String>> {
    let start = TokenBucket::period_start(event.at).timestamp_micros();
    let current: Option<[u64; 4]> = tx
        .query_row(
            "SELECT input, output, cache_read, cache_write FROM usage_bucket
             WHERE start_us = ?1 AND vendor = ?2 AND model = ?3",
            params![start, event.vendor, event.model],
            |row| {
                Ok([
                    count_from_sql(row.get(0)?),
                    count_from_sql(row.get(1)?),
                    count_from_sql(row.get(2)?),
                    count_from_sql(row.get(3)?),
                ])
            },
        )
        .optional()?;
    let base = current.unwrap_or([0; 4]);
    let delta = [
        event.input,
        event.output,
        event.cache_read,
        event.cache_write,
    ];
    let mut next = [0u64; 4];
    let mut underflowed = false;
    for index in 0..4 {
        next[index] = if add {
            base[index].saturating_add(delta[index])
        } else {
            underflowed |= base[index] < delta[index];
            base[index].saturating_sub(delta[index])
        };
    }
    if next.iter().all(|count| *count == 0) {
        tx.execute(
            "DELETE FROM usage_bucket WHERE start_us = ?1 AND vendor = ?2 AND model = ?3",
            params![start, event.vendor, event.model],
        )?;
    } else {
        tx.execute(
            "INSERT OR REPLACE INTO usage_bucket
                 (start_us, vendor, model, input, output, cache_read, cache_write)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                start,
                event.vendor,
                event.model,
                count_to_sql(next[0]),
                count_to_sql(next[1]),
                count_to_sql(next[2]),
                count_to_sql(next[3]),
            ],
        )?;
    }
    Ok(underflowed.then(|| {
        format!(
            "桶减到负数：{}|{}|{}，已按 0 处理",
            event.vendor,
            event.model,
            micros_to_time(start)
        )
    }))
}

// ==================================================================== 建库与损坏

/// 起一个空库：建表、写版本。
fn create_fresh(path: &Path) -> Result<Connection, StoreError> {
    let conn = Connection::open(path).map_err(|error| StoreError::sqlite(path, error))?;
    // 空文件此刻已经建出来了；先收紧再 `prepare`，`-wal` / `-shm` 就按 0600 建。
    // 收不紧不拦启动，理由见 [`SqliteStore::open`]。
    let _ = restrict_to_owner(path);
    prepare(&conn).map_err(|error| StoreError::sqlite(path, error))?;
    initialize(&conn).map_err(|error| StoreError::sqlite(path, error))?;
    Ok(conn)
}

/// [`open_existing`] 不合格时的三种理由：损坏（走 [`OnCorrupt`]）、版本过新与迁移失败
/// （后两种不看 [`OnCorrupt`]，直接报错）。
enum ExistingOpenError {
    /// 锁竞争、磁盘满、权限与 IO 等操作错误，不隔离原库。
    Operational(rusqlite::Error),
    /// 打不开、或 `integrity_check` 不是 `ok`。
    Corrupt(String),
    /// 迁移事务失败，已回滚，文件仍是完整的旧版本。
    MigrationFailed(String),
    /// `user_version` 比本版本支持的更新。
    TooNew {
        /// 存档里的 `user_version`。
        found: i64,
        /// 本版本认得的 `user_version`。
        supported: i64,
    },
}

/// 只有 SQLite 明确确认格式损坏，才允许移动原库；BUSY/IO/FULL 等一律保留。
fn classify_open_error(error: rusqlite::Error) -> ExistingOpenError {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
    ) {
        ExistingOpenError::Corrupt(error.to_string())
    } else {
        ExistingOpenError::Operational(error)
    }
}

/// 打开一个已经在的存档并验一遍，旧版本顺手逐步迁移到当前版本；第二个返回值表示账本
/// 被迁移改动过（只有 v1 → v2 改账本，v2 → v3 只加列）。
/// **不合格时返回理由**，由调用方按 [`ExistingOpenError`] 处置——只有损坏经过
/// [`OnCorrupt`]。
fn open_existing(path: &Path) -> Result<(Connection, bool), ExistingOpenError> {
    let mut conn = Connection::open(path).map_err(classify_open_error)?;
    // 版本号先于一切写操作读：`prepare` 里的 `journal_mode = WAL` 是持久属性，会改写
    // 文件头，更新版本的存档在报 `TooNew` 之前一个字节都不该动。读 `user_version`
    // 本身只读文件头，读不出来就是「这不是个数据库」，照旧归损坏。
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(classify_open_error)?;
    if version > SqliteStore::SCHEMA_VERSION {
        return Err(ExistingOpenError::TooNew {
            found: version,
            supported: SqliteStore::SCHEMA_VERSION,
        });
    }
    prepare(&conn).map_err(classify_open_error)?;
    let check: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(classify_open_error)?;
    if check != "ok" {
        return Err(ExistingOpenError::Corrupt(format!(
            "integrity_check：{check}"
        )));
    }
    // 每一步迁移一个事务：失败时那一步整个回滚，文件仍是完整的上一版，原地留着下次再试。
    let migrated = version == 1;
    if migrated {
        migrate_from_v1(&mut conn).map_err(|error| {
            ExistingOpenError::MigrationFailed(format!("从 v1 迁移失败：{error}"))
        })?;
    }
    if version == 1 || version == 2 {
        migrate_from_v2(&mut conn).map_err(|error| {
            ExistingOpenError::MigrationFailed(format!("从 v2 迁移失败：{error}"))
        })?;
    }
    // 版本 0 是「还没建过表」（空库或别人建的空文件），建表本身是幂等的。
    initialize(&conn).map_err(classify_open_error)?;
    Ok((conn, migrated))
}

/// v1 → v2（docs/09「从 v1 到 v2」），一个事务：
///
/// 1. v1 的 `usage_event`（主键 `(source, key)`）改名让位，按 v2 建表，桶清空；
/// 2. 键先按 [`with_path`] 改写，v1 每一行按 rowid 顺序走 [`record_one`]：来源集合一行不少，
///    同 `(vendor, 新键)` 留四项总和最大的那份（平局留 rowid 最小的），桶随之增量建出，
///    全 0 的桶不留；
/// 3. 版本号在同一个事务里写成 2（不是当前版本：v2 → v3 是下一个事务）——中途崩溃回到
///    完整的 v1，下次重来，不会把已带路径的键再改写一遍；
/// 4. `source_offset` 全部行的已读字节清零，`size` 与 `modified_us` 保留（重写判定靠它们）：
///    v2 首轮把两家已追踪的文件都从 0 重读，把翻译器状态丢失期间少记的响应补回账本，
///    重读到的旧响应由幂等写吸收，不会重复。
///
/// 修订号由调用方从 1 起算，主界面下一次条件取数会拿到新桶。
fn migrate_from_v1(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "ALTER TABLE usage_event RENAME TO usage_event_v1;
         DROP INDEX IF EXISTS usage_event_by_session;
         DROP INDEX IF EXISTS usage_event_by_at;
         DELETE FROM usage_bucket;",
    )?;
    // 已在的表不重建，所以 `source_offset` 仍是 v1 / v2 的三列，留给 v2 → v3 加列。
    tx.execute_batch(SCHEMA)?;
    write_version(&tx, 2)?;
    for mut event in select_events(&tx, "usage_event_v1 ORDER BY rowid")? {
        event.key = with_path(&event.source, &event.key);
        // 桶从空建起，减的都是刚加进去的，不会减出负数。
        record_one(&tx, &event)?;
    }
    tx.execute_batch("DROP TABLE usage_event_v1;")?;
    tx.execute("UPDATE source_offset SET bytes = 0", [])?;
    tx.commit()
}

/// v2 → v3（docs/09「从 v2 到 v3」），一个事务：`source_offset` 加 `identity` 与 `state`
/// 两列，旧行两列为空；版本号同一事务写成 3。已读字节不动——没有身份的旧行不算换了文件，
/// 没有状态的 Codex 文件下次续读时预热一次前缀。
fn migrate_from_v2(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "ALTER TABLE source_offset ADD COLUMN identity INTEGER;
         ALTER TABLE source_offset ADD COLUMN state TEXT;",
    )?;
    write_version(&tx, 3)?;
    tx.commit()
}

/// 连接级的三条 PRAGMA。WAL 让写不阻塞读；`synchronous = NORMAL` 下，
/// 进程被 kill（含 SIGKILL）不丢已提交事务，但掉电或内核崩溃可能丢最后几个
/// 事务——那两种情况超出 WAL 的保证范围，`synchronous = FULL` 才罩得住，
/// 换来的是每次提交多一次 fsync。`busy_timeout` 给同机两个句柄互等留出时间。
fn prepare(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_secs(10))?;
    // journal_mode 会返回一行，只能用查询跑。
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

/// 建表并写版本。幂等：表用 `IF NOT EXISTS`，版本用覆盖写。
fn initialize(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    write_version(conn, SqliteStore::SCHEMA_VERSION)
}

/// 版本号同时写进 `PRAGMA user_version` 与 `meta.schema_version`。在事务里调用时随事务提交或回滚。
fn write_version(conn: &Connection, version: i64) -> rusqlite::Result<()> {
    conn.pragma_update(None, "user_version", version)?;
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?1)",
        params![version.to_string()],
    )?;
    Ok(())
}

/// 把 `path` 改名成 `<原名><prefix><微秒 epoch>`，同名往后加序号；
/// sqlite 的 `-wal` / `-shm` 跟着一起搬，留下的那一份才是完整可恢复的。
///
/// 时间戳是微秒 epoch 整数，不是格式化时间——文件名也是一种标识
/// （docs/06「身份标识不许依赖展示格式」），而且 `:` 在 Windows 上非法。
fn quarantine(path: &Path, prefix: &str, now: DateTime<Utc>) -> io::Result<PathBuf> {
    let stamp = now.timestamp_micros();
    let mut target = with_suffix(path, &format!("{prefix}{stamp}"));
    let mut serial = 1;
    while target.exists() {
        target = with_suffix(path, &format!("{prefix}{stamp}-{serial}"));
        serial += 1;
    }
    // 先搬伴随文件：新库必须看不到上一份的 WAL。
    for companion in ["-wal", "-shm"] {
        let from = with_suffix(path, companion);
        if from.exists() {
            fs::rename(&from, with_suffix(&target, companion))?;
        }
    }
    fs::rename(path, &target)?;
    Ok(target)
}

/// 在文件名后面接一段后缀（`store.sqlite` → `store.sqlite.corrupt-…`）。
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// 写一行 `source_offset`：`save_offset` 与旧 JSON 导入共用。
fn insert_offset(conn: &Connection, path: &str, offset: &ReadOffset) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT OR REPLACE INTO source_offset (path, bytes, size, modified_us, identity, state)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            path,
            count_to_sql(offset.bytes),
            offset.size.map(count_to_sql),
            offset.modified.map(|time| time.timestamp_micros()),
            offset.identity.map(count_to_sql),
            offset.state,
        ],
    )
}

/// 先完成旧 JSON 导入再公布正式库，避免失败留下的空库屏蔽下一次重试。
fn import_legacy(path: &Path, json: &Path) -> Result<(Connection, Vec<String>), StoreError> {
    static NEXT_IMPORT: AtomicU64 = AtomicU64::new(0);
    let staging = loop {
        let serial = NEXT_IMPORT.fetch_add(1, Ordering::Relaxed);
        let candidate = with_suffix(path, &format!(".importing-{}-{serial}", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => break candidate,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(StoreError::write(&candidate, error)),
        }
    };
    let mut conn = create_fresh(&staging)?;
    let notes = import_json(&mut conn, json).map_err(|detail| StoreError::MigrationFailed {
        path: json.to_path_buf(),
        detail: format!("旧 JSON 导入失败：{detail}"),
    })?;
    // 转为单文件后关闭，保证发布的主文件含全部已提交数据，而不依赖暂存 WAL。
    let _: String = conn
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .map_err(|error| StoreError::sqlite(&staging, error))?;
    conn.close()
        .map_err(|(_, error)| StoreError::sqlite(&staging, error))?;
    // hard_link 是原子的“不覆盖”发布；并发启动已经建立正式库时直接失败，不能覆盖它。
    fs::hard_link(&staging, path).map_err(|error| StoreError::write(path, error))?;
    // 只移除本次创建的暂存链接；正式链接已持有完整数据，原 JSON 尚未移动。
    fs::remove_file(&staging).map_err(|error| StoreError::write(&staging, error))?;
    let (conn, _) = open_existing(path).map_err(|error| match error {
        ExistingOpenError::Operational(error) => StoreError::sqlite(path, error),
        ExistingOpenError::Corrupt(detail) => StoreError::Corrupt {
            path: path.to_path_buf(),
            detail,
        },
        ExistingOpenError::MigrationFailed(detail) => StoreError::MigrationFailed {
            path: path.to_path_buf(),
            detail,
        },
        ExistingOpenError::TooNew { found, supported } => StoreError::TooNew {
            path: path.to_path_buf(),
            found,
            supported,
        },
    })?;
    Ok((conn, notes))
}

/// token 计数、字节数与文件身份在内存里是 `u64`，SQLite 的整数列是有符号 64 位。
///
/// 按位转换而不是截断：`u64` → `i64` → `u64` 是**无损往返**，一个 token 都不会变。
/// 真出现大于 `i64::MAX` 的计数时列里会是负数，但那种数不可能来自真实用量，
/// 而且读回来仍然等于原值——比「存不进去」或「悄悄截断成最大值」都好。
fn count_to_sql(count: u64) -> i64 {
    count as i64
}

fn count_from_sql(value: i64) -> u64 {
    value as u64
}

/// 微秒 epoch 转回时间。超出 `DateTime` 表示范围的值只可能来自外部改动，
/// 退化成 epoch 而不是 panic。
fn micros_to_time(micros: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_micros(micros).unwrap_or_default()
}

// ==================================================================== 导入

/// 把同目录的旧 `store.json` 一次性导进空库。返回若干条「值得记下但不算失败」的说明。
///
/// **桶不信 JSON**：先写事件，再由事件重算桶；JSON 里的 buckets 只用来比对，
/// 不一致时记一句警告。整个过程一个事务，失败由调用方清半成品。
fn import_json(conn: &mut Connection, json: &Path) -> Result<Vec<String>, String> {
    let text = fs::read_to_string(json).map_err(|error| format!("读不出旧存档：{error}"))?;
    let archive = parse_archive(&text)?;
    let mut notes = Vec::new();

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| error.to_string())?;
    write_archive(&tx, &archive).map_err(|error| format!("写不进 sqlite：{error}"))?;
    if !buckets_agree(&tx, &archive).map_err(|error| format!("读不回桶：{error}"))? {
        notes.push("旧存档里的桶与按 (vendor, key) 去重后的事件对不上，桶已按事件重算".to_string());
    }
    tx.commit().map_err(|error| error.to_string())?;
    Ok(notes)
}

/// 六张表一次写完；事件走 v2 写路径（旧键先带路径），桶由事件算出。
fn write_archive(tx: &Transaction<'_>, archive: &ParsedArchive) -> rusqlite::Result<()> {
    for (path, offset) in &archive.offsets {
        // 旧 JSON 没有 identity 与 state 两个键，读回为空，照写。
        insert_offset(tx, path, offset)?;
    }
    for sample in &archive.samples {
        tx.execute(
            "INSERT OR IGNORE INTO quota_sample
                 (window_id, vendor, observed_at_us, remaining_pct, reset_at_us)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                sample.window_id,
                sample.vendor,
                sample.observed_at.timestamp_micros(),
                sample.remaining_pct,
                sample.reset_at.map(|time| time.timestamp_micros()),
            ],
        )?;
    }
    for key in &archive.announced {
        tx.execute(
            "INSERT OR IGNORE INTO announced (key) VALUES (?1)",
            params![key],
        )?;
    }
    if let Some(report) = &archive.report {
        let body = serde_json::to_string(report).expect("报告是可序列化的纯数据");
        tx.execute(
            "INSERT OR REPLACE INTO retained_report (id, generated_at_us, body)
             VALUES (1, ?1, ?2)",
            params![report.generated_at.timestamp_micros(), body],
        )?;
    }
    for event in &archive.events {
        let event = UsageEvent {
            key: with_path(&event.source, &event.key),
            ..event.clone()
        };
        // 空库里只有本次导入加过的桶，减法减的都是刚加进去的，不会减出负数。
        record_one(tx, &event)?;
    }
    Ok(())
}

/// 重算出来的桶与 JSON 里那一份是不是逐条相等。
fn buckets_agree(tx: &Transaction<'_>, archive: &ParsedArchive) -> rusqlite::Result<bool> {
    let mut statement = tx.prepare(
        "SELECT start_us, vendor, model, input, output, cache_read, cache_write
         FROM usage_bucket ORDER BY start_us, vendor, model",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            (
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ),
            [
                count_from_sql(row.get(3)?),
                count_from_sql(row.get(4)?),
                count_from_sql(row.get(5)?),
                count_from_sql(row.get(6)?),
            ],
        ))
    })?;
    let computed: BTreeMap<(i64, String, String), [u64; 4]> =
        rows.collect::<rusqlite::Result<_>>()?;
    let declared: BTreeMap<(i64, String, String), [u64; 4]> = archive
        .buckets
        .iter()
        .map(|bucket| {
            (
                (
                    bucket.start.timestamp_micros(),
                    bucket.vendor.clone(),
                    bucket.model.clone(),
                ),
                [
                    bucket.input,
                    bucket.output,
                    bucket.cache_read,
                    bucket.cache_write,
                ],
            )
        })
        .collect();
    Ok(computed == declared)
}
