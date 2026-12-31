//! Agent 的描述性模型：Registry 知道一个客户端长什么样，
//! 以及本机探测到了什么。
//!
//! 账号模型不在这里：报告出口用协议包的 `AccountInfo`
//! （`{vendor, key, plan, observedAt, isCurrent}`，`key` 已经是 HMAC 后的值）。

use std::collections::BTreeMap;

/// 一个 Agent 客户端的静态描述：Registry 能探测它、也能为它挑到对应的 adapter。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AgentInfo {
    /// 稳定的小写 id，例如 'claude'、'codex'。同时用作各处的 vendor 值。
    pub id: String,

    /// 展示名，例如 'Claude Code'。
    pub display_name: String,
}

impl AgentInfo {
    /// 两个字段都是常量，由 Registry 在编译期写死。
    pub fn new(id: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display_name: display_name.into(),
        }
    }
}

/// `AgentAdapter::detect` 探测到的结果。
///
/// 每个字段都是可选的：有的 Agent 没有可执行文件（只有本地记录），
/// 有的没有数据目录，有的给不出版本号。探测不到就留 [`Default`]。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Installation {
    /// Agent 自己那个可执行文件的路径；没有可跑的二进制时为 `None`。
    pub executable: Option<String>,

    /// Agent 存放日志、数据库和配置的目录。顺序有意义，换序即不等。
    pub data_directories: Vec<String>,

    /// 已装版本号；读不到时为 `None`。
    pub version: Option<String>,

    /// `detect()` 留给自家各项能力用的私有事实，例如 `CODEX_HOME`。
    ///
    /// 领域层不解释里面的内容，只负责原样传递。用 `BTreeMap`：相等性与插入顺序无关，
    /// 迭代序又可复现。
    pub details: BTreeMap<String, String>,
}
