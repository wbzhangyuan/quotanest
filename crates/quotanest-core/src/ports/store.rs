//! Store 端口：持久化来源文件的读取偏移、额度采样、token 账本（事件加派生桶）、
//! 已宣布事件、上次发出的报告。生产实现是 collector 的 `SqliteStore`
//! （`<appData>/store.sqlite`，八张表，见 docs/09-sqlite-store.md），测试用 `MemoryStore`，
//! 核心不认识磁盘。

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use quotanest_protocol::models::{TokenBucket, UsageReport};
use serde::{Deserialize, Serialize};

use crate::domain::{QuotaSample, UsageEvent};

/// `PlatformFileSystem::read_bytes` 的增量读取上次停在哪里。
///
/// **键名是旧 `store.json` 存档格式**：`bytes`、`size`、`modified`。这个类型今天只在
/// 导入路径（`server/store/json_archive.rs` 只读解析旧存档）里读回，用来把数据搬进
/// `SqliteStore`；不要为了「更像 SQLite」去改这些键名，会读不出旧存档。
/// **没记的字段不写键**——这一条与同在存档里的 [`QuotaSample`] 相反
/// （那边 `resetAt` 为空时显式写 `null`），别照抄隔壁。
/// 只有 `bytes` 的老格式也要能读，那是早期存档的形状。
/// `identity` 与 `state` 是 SQLite 存档才有的字段，旧 `store.json` 里没有这两个键，读回为 `None`。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ReadOffset {
    /// 已读字节数，从文件头算起。下次从这里继续。
    pub bytes: u64,

    /// 上次读取时文件的总字节数；`None` 表示没记。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,

    /// 上次读取时文件的修改时间，UTC；`None` 表示没记。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "quotanest_protocol::datetime::optional"
    )]
    pub modified: Option<DateTime<Utc>>,

    /// 上次读取时文件的身份（见 `FileInfo::identity`）；`None` 表示没记。
    /// 存的与本次 `stat` 的都有值且不同，就是同一路径换了一个文件，按重写处理。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<u64>,

    /// adapter 私有的翻译状态，对应 `bytes` 之前那段前缀；不透明字符串，内容自带版本号。
    /// 与偏移同一次提交，所以批次作废时两者一起作废。纯函数翻译器恒为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

impl ReadOffset {
    /// 只知道读到第几字节，不知道当时的大小与修改时间。
    ///
    /// 老记录就是这个样子，配方（判断文件有没有被重写）会退化成只按大小判断。
    pub const fn new(bytes: u64) -> Self {
        Self {
            bytes,
            size: None,
            modified: None,
            identity: None,
            state: None,
        }
    }

    /// 连当时看到的文件大小与修改时间一起记下。
    ///
    /// 配方用这两项判断文件有没有被重写：变小、大小不变但修改时间变了、
    /// 或内容比已存偏移还短，三者任一就是被重写。
    pub const fn with_stat(bytes: u64, size: u64, modified: DateTime<Utc>) -> Self {
        Self {
            bytes,
            size: Some(size),
            modified: Some(modified),
            identity: None,
            state: None,
        }
    }

    /// 记下读取时的文件身份。
    #[must_use]
    pub fn with_identity(mut self, identity: Option<u64>) -> Self {
        self.identity = identity;
        self
    }

    /// 记下读到 `bytes` 为止的翻译状态。
    #[must_use]
    pub fn with_state(mut self, state: Option<String>) -> Self {
        self.state = state;
        self
    }
}

/// 核心需要外界提供的持久化能力。实现可以是内存、JSON 文件或 SQLite。
///
/// 两条贯穿整个端口的形状约定：
///
/// - **写方法取 `&self`**：Store 句柄被两条线（活动线、额度线）共享成
///   `Arc<dyn Store>`，写状态由实现自己用内部可变性（`Mutex` 之类）兜住。
/// - **方法不返回 `Result`**：端口不表达「存取失败」。读方法按
///   「内存里已经有」的语义服务，落盘失败是实现自己的事（本地日志），
///   实在过不去只能 panic——应用层那两条线会在任务边界兜住 panic，
///   一轮失败不该掀翻整台守护进程。
pub trait Store: Send + Sync {
    /// `path` 上次读到哪里；从没读过返回 `None`。
    fn offset(&self, path: &str) -> Option<ReadOffset>;

    /// 记下 `path` 的新偏移。一轮读取里它最后落盘：中间崩溃只会重读同一段字节，
    /// 由 [`Store::record_usage`] 的幂等写吸收。
    fn save_offset(&self, path: &str, offset: ReadOffset);

    /// 追加额度采样。`SqliteStore` 以 `(window_id, observed_at)` 为主键落盘，
    /// 同一窗口同一微秒的两条采样只留先到的一条；`MemoryStore` 不去重、全留。
    /// 生产上采样节奏够不着同一微秒两次，这条差异碰不到。
    fn append_quota_samples(&self, samples: &[QuotaSample]);

    /// `window_id` 中 `observed_at >= since` 的采样，最早的在前。
    fn samples(&self, window_id: &str, since: DateTime<Utc>) -> Vec<QuotaSample>;

    /// 已经宣布过的事件键集合。
    ///
    /// 用 [`BTreeSet`]，与领域层 `quota_alerts` 的 `newly_announced` 对齐：
    /// 键本身没有顺序语义，只求可复现。
    fn announced(&self) -> BTreeSet<String>;

    /// 记下一个已宣布的事件键。
    fn mark_announced(&self, key: &str);

    /// 删掉不在 `keep` 里的已宣布键。定期调用，集合才不会无限增长。
    fn prune_announced(&self, keep: &BTreeSet<String>);

    /// 上次保留的报告；还没有就是 `None`。启动时先把它发出去，用户不用等第一次采集。
    fn retained_report(&self) -> Option<UsageReport>;

    /// 保留这份报告，取代上一次的。
    fn retain(&self, report: &UsageReport);

    /// 把这批事件写进 token 账本，并把派生桶按精确增量改掉。
    ///
    /// 契约（docs/20「账本身份」、docs/21「账本的合并规则」）：
    /// * `(vendor, key)` 是事件的唯一键：同一次模型响应不论被抄进几个文件，都是同一条事件。
    ///   每条事件另有一个**来源集合**，记着哪些文件读到过它；`event.source` 总会被加进去。
    /// * 还没有同键事件：插入，加进桶。
    /// * `source` 与 `session_id` 只作信息，一律保留首次读到的，不参与「值变没变」的判断：
    ///   fork、resume 会把同一条消息抄进另一个会话的文件，复制品只差这两项。
    ///   例外：已有事件的 `session_id` 为 `None`（未知，如旧 `store.json` 导入的行）而新读到的
    ///   有值时，用新值补上并改写事件，但不算值变化，桶不动。
    /// * 已有同键事件，新读到的一份 [`UsageEvent::total`] 不大于已有的：只把 `source` 加进
    ///   来源集合，事件与桶都不动。同一批证据喂两次、同一次响应从另一个文件再读到一次、
    ///   先读到最终快照后读到中间快照，结果都不变。
    /// * 新读到的一份总和更大：从旧事件所属的桶里减掉旧值，再把新值加进新事件所属的桶；
    ///   事件被新值（连同 `at`、`model`）覆盖，但 `source` 与 `session_id` 保留首次读到的。
    ///   合并因此可交换、幂等，与读取顺序无关。
    ///   只走增量，不整桶重算——重算要把全部事件再扫一遍，而报告每一轮都要组装。
    /// * 桶键是 `(vendor, model, 15 分钟 UTC 起点)`，起点用
    ///   [`TokenBucket::period_start`] 对齐；本地时间与 UTC 的同一瞬间必须落进同一个桶。
    /// * 不变量：每个桶恒等于其事件之和。
    ///
    /// 当前没有任何实现做清理（用户裁定，留待以后再定）；若将来加保留期，
    /// 裁的时候要先删事件再从桶里减掉，才守得住上面的不变量。
    fn record_usage(&self, events: &[UsageEvent]);

    /// 撤回 `source` 这个来源文件的贡献：把它从每条事件的来源集合里去掉；来源集合因此变空的
    /// 事件删掉，并从桶里减掉；还被别的文件持有的事件原样不动。
    ///
    /// 文件变小、大小不变但修改时间变了、或内容比已存偏移还短，三者任一就是被重写。
    /// 调用方必须先撤回再喂新证据，然后从 0 重读这个文件。撤回的是一个文件的贡献，
    /// 不是整台状态机。
    fn forget_source(&self, source: &str);

    /// `start >= since`（包含下界）的桶，按 start 升序，同 start 内按 vendor、
    /// 再按 model 升序。四个计数全为 0 的桶可以不返回。
    fn token_buckets(&self, since: DateTime<Utc>) -> Vec<TokenBucket>;

    /// 桶起点落在 [start, end) 的有界查询，排序与 token_buckets 相同。
    /// 默认实现兼容既有 Store；持久化实现应在存储端限制上下界。
    fn token_buckets_between(&self, start: DateTime<Utc>, end: DateTime<Utc>) -> Vec<TokenBucket> {
        if start >= end {
            return Vec::new();
        }
        self.token_buckets(start)
            .into_iter()
            .take_while(|bucket| bucket.start < end)
            .collect()
    }
}
