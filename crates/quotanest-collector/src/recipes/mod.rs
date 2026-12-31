//! 配方：大多数 Agent 的取数方式就那么几种，做成可组合的零件，adapter 只填参数。

// 按候选路径与扩展名找可执行文件。
pub mod executable_locator;
// 拉起子进程、写一行请求、逐行找响应，超时即杀。
pub mod engine_session;
// 用引擎会话读一次额度。
pub mod engine_quota;
// JSON-RPC 握手后调几个方法读额度。
pub mod rpc_quota;
// 按偏移增量读追加日志，只喂完整行；被重写则报撤回并从头读。
pub mod jsonl_activity;
// 按修改元数据读完整 JSON 会话快照。
pub mod json_activity;
// 短子进程与经 stdin 配置传递请求头的只读 HTTP JSON 查询。
pub mod http_quota;

pub use self::engine_quota::*;
pub use self::engine_session::*;
pub use self::executable_locator::*;
pub use self::http_quota::*;
pub use self::json_activity::*;
pub use self::jsonl_activity::*;
pub use self::rpc_quota::*;
