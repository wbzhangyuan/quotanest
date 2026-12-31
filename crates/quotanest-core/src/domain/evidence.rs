//! 证据：adapter 从自家记录里翻译出来的事实。
//!
//! adapter 只翻译，从不判断。它读到的每条记录变成零条或多条证据，按它观察到的
//! 顺序交出来。回合状态机把这些证据变成会话与回合，token 账本把其中的
//! [`EvidenceKind::TokensUsed`] 变成 `UsageEvent` 与 15 分钟的桶——规则只写一次，
//! 对所有 Agent 相同。
//!
//! 形状是「外层 [`Evidence`] 带公共字段 + [`EvidenceKind`] 枚举带各自字段」：
//! 公共字段只写一遍，而每种证据各自带什么由枚举变体钉死，
//! 新增一种证据时编译器会把所有 `match` 点都报出来。

use chrono::{DateTime, Utc};

/// 一条证据：四个公共字段，加上 [`EvidenceKind`] 说明它讲的是哪件事。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Evidence {
    /// agent 自己的会话标识。跨多次增量读取保持稳定。
    pub session_id: String,

    /// agent 记录这件事的时间。类型是 `DateTime<Utc>`，所以「一律 UTC」
    /// 在这里由类型保证，adapter 翻译时负责把任何时区换算过来。
    pub at: DateTime<Utc>,

    /// 子 agent、sidechain 与合成错误记录。adapter 负责标记；状态机只让它刷新
    /// 已知会话的活动时间，未知会话整条丢弃，不产生幽灵会话。
    pub is_sidechain: bool,

    /// 这条证据说的是哪件事。
    pub kind: EvidenceKind,
}

impl Evidence {
    /// 构造一条非 sidechain 的证据；要标记成 sidechain 就再链一次
    /// [`Evidence::with_sidechain`]。
    pub fn new(session_id: impl Into<String>, at: DateTime<Utc>, kind: EvidenceKind) -> Self {
        Self {
            session_id: session_id.into(),
            at,
            is_sidechain: false,
            kind,
        }
    }

    /// 标记这条证据来自 sidechain（子 agent、合成错误记录）。
    #[must_use]
    pub fn with_sidechain(mut self, is_sidechain: bool) -> Self {
        self.is_sidechain = is_sidechain;
        self
    }
}

/// 六种证据各自携带的事实。**这六个词是所有 adapter 的公共词汇**，
/// 加一种就等于给全部 Agent 加，动它之前先读 docs/05 的领域层一节。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EvidenceKind {
    /// 关于会话本身的事实。每个字段都可空，`None` 表示「这条不带这个信息」，
    /// 状态机保留原值。`title` 取第一个非空值，其余字段取最新值。
    SessionMeta {
        /// 通常是用户的第一句话，adapter 已经裁过一次。状态机还会按自己的字节预算
        /// 再裁一次，不信任 adapter 的长度。
        title: Option<String>,
        /// 只要目录名，不要完整路径。传了完整路径也不算错：状态机只留最后一段。
        workspace: Option<String>,
        /// 这次会话用的模型名。
        model: Option<String>,
        /// 用户从哪里跑的 agent：'cli'、'ide'、'sdk'……状态机暂不透出：
        /// 报告模型里没有地方放它。
        entrypoint: Option<String>,
    },

    /// 用户发了一条 prompt。回合开始，并无条件取代该会话此前的回合。
    TurnStarted {
        /// 回合的稳定 id，例如 prompt 记录的 uuid。事件去重靠它。没有 uuid 时 adapter 退到
        /// `t<微秒 epoch>`。只有 UUID 形状的 id 在去重键里去掉会话 id，见 [`super::announced_key`]。
        turn_id: String,
    },

    /// agent 答完了。
    TurnCompleted {
        /// agent 最后一条可见回复。`None` 表示沿用状态机已有的消息。
        message: Option<String>,
    },

    /// 回合结束但没有答案：用户打断、客户端退出、出错。中断不带消息，
    /// 状态机保留此前看到的文本。
    TurnInterrupted,

    /// agent 还在干活：一次工具调用、一段中间回复、一条进度记录。
    ToolActivity {
        /// 工具名，例如 'Read'、'Bash'。
        tool: Option<String>,
        /// 随这次活动出现的可见文本，没有就是 `None`。
        message: Option<String>,
    },

    /// 一次模型响应花掉的 token。整数，不四舍五入。
    ///
    /// 这条证据不进回合状态机的聚合：状态机只用它刷新已知会话的活动时间，真正的
    /// 累加在 Store 的 token 账本里，由应用层把它翻译成 `UsageEvent` 再 recordUsage。
    /// 账本按模型分桶、不按会话分，所以子 agent 花的额度一样算数。
    TokensUsed {
        /// 读到这条证据的文件路径。账本把它加进事件的来源集合：文件被重写时，
        /// 先 `Store::forget_source(source)` 把这个文件从来源集合里撤掉再从 0 重读，
        /// 所以每条证据都要记得自己是从哪个文件读出来的。
        source: String,
        /// adapter 给这次响应的稳定 id，在同一厂商内全局唯一：账本以 `(vendor, key)`
        /// 认事件，同一次响应被抄进几个文件、被重复读到几次，都只算一次。
        ///
        /// 键的约定（docs/20「账本身份」）：
        /// * 内容键，厂商给了全局 id，不带路径：Claude 一次 API 响应会写成多行、usage 重复，
        ///   键取 `m:<message.id>`，没有则用 `r:<requestId>`；Codex `token_usage_record`
        ///   取 `payload.usage`，键 `r:<payload.response_id>`。
        /// * 文件局部键，没有全局 id，必须带路径：Codex `event_msg/token_count` 取
        ///   `payload.info.last_token_usage`，键 `c:<path>:<顶层 ordinal>`；两家各自的 id
        ///   都取不到时退到 `n:<path>:<行偏移>`。
        /// * Codex 一个文件里出现过 `token_usage_record` 就整份忽略 `token_count`——
        ///   两种键认不出是同一次响应，都发就翻倍。取的都是单次增量、从不做差。
        key: String,
        /// 这次响应用的模型名，账本按它分桶。
        model: String,
        /// 输入 token 数。
        input: u64,
        /// 输出 token 数。
        output: u64,
        /// 命中缓存读取的 token 数。
        cache_read: u64,
        /// 写入缓存的 token 数。
        cache_write: u64,
    },
}
