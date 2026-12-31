//! token 账本的记录单位：一次模型响应花掉的 token。
//!
//! [`EvidenceKind::TokensUsed`] 是 adapter 翻译出来的证据，[`UsageEvent`] 是账本存下来的那一条。
//! 账本以 `(vendor, key)` 为唯一键幂等写入（同一次响应抄进几个文件都只算一次），
//! 再按 15 分钟 × 厂商 × 模型维护 `TokenBucket`；桶永远等于其事件之和，
//! 所以同一批证据喂两次结果不变。

use chrono::{DateTime, Utc};

use super::evidence::{Evidence, EvidenceKind};

/// 账本里的一条事件：某次响应的 token 计数。
///
/// 值对象，十个字段全同即相等。同 `(vendor, key)` 的两份值不同时，账本留 [`UsageEvent::total`]
/// 更大的那份，相等留已有的；`source` 与 `session_id` 只作信息，不参与这个判断。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UsageEvent {
    /// 首次读到这条事件的文件路径，只作信息。撤回的单位是账本里每条事件的来源集合：
    /// `Store::forget_source(path)` 把 `path` 从集合里去掉，集合空了事件才删。
    pub source: String,

    /// adapter 给这次响应的稳定 id，见 [`EvidenceKind::TokensUsed`] 的键约定。
    /// 与 `vendor` 合起来是账本的唯一键。
    pub key: String,

    /// 首次读到这条事件时它所属的会话 id，取自 [`Evidence::session_id`]，只作信息：
    /// 同一次响应被抄进别的会话的文件时，账本保留首次读到的，不算值变化；
    /// 首次为 `None`（未知）时由后读到的值补上。
    /// JSON 存档不记这个字段，从它读回的行一律为 `None`；SQLite 存档记，只有从旧 JSON 导入的行为 `None`。
    pub session_id: Option<String>,

    /// 这次响应发生的时间，永远是 UTC。桶的归属由它决定：桶按 UTC 的 15 分钟起点分，
    /// 同一瞬间的本地时间与 UTC 时间必须落进同一个桶。
    pub at: DateTime<Utc>,

    /// 厂商，例如 'claude'、'codex'。同名模型跨厂商分属不同的桶。
    pub vendor: String,

    /// 模型名。桶按 (vendor, model, 15 分钟起点) 分。
    pub model: String,

    /// 输入 token 数。
    pub input: u64,

    /// 输出 token 数。
    pub output: u64,

    /// 命中缓存读取的 token 数。
    pub cache_read: u64,

    /// 写入缓存的 token 数。
    pub cache_write: u64,
}

impl UsageEvent {
    /// 四个 token 计数之和。同 `(vendor, key)` 值不同时账本留总和更大的那份：
    /// 流式快照的 `output` 只增不减，总和最大的就是最终值，合并因此与读取顺序无关。
    /// 计数来自外部文件，饱和相加，不因离谱的值溢出。
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }

    /// 从一条 `TokensUsed` 证据翻译出事件。`vendor` 由调用方给：证据属于哪个
    /// Agent 是 adapter 注册时就知道的事，证据本身不带厂商。
    ///
    /// 证据不是 `TokensUsed` 变体时返回 `None`：`EvidenceKind` 是一个枚举，
    /// 「只接受这一个变体」在类型上表达不了，只能运行时匹配。
    pub fn from_evidence(evidence: &Evidence, vendor: impl Into<String>) -> Option<Self> {
        let EvidenceKind::TokensUsed {
            source,
            key,
            model,
            input,
            output,
            cache_read,
            cache_write,
        } = &evidence.kind
        else {
            return None;
        };
        Some(Self {
            source: source.clone(),
            key: key.clone(),
            session_id: Some(evidence.session_id.clone()),
            at: evidence.at,
            vendor: vendor.into(),
            model: model.clone(),
            input: *input,
            output: *output,
            cache_read: *cache_read,
            cache_write: *cache_write,
        })
    }
}
