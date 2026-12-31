//! 领域层：证据词汇、回合状态机、额度规则与报告组装。
//!
//! adapter 只做「翻译」不做「判断」：把各家日志翻成 [`evidence`] 里的公共证据词汇；
//! 回合状态、额度归一化与告警、读取节奏、事件去重、报告组装都在这一层判定一次，
//! 对所有 Agent 相同。

// 快照模型。单独成文件，方便状态机与报告组装各自引用。
pub mod activity;
// 小组件与菜单栏的最小摘要，不含账号或正文。
pub mod compact_summary;
pub mod system_monitor;
pub mod widget_content;
// Agent 的描述性模型与本机探测结果。
pub mod agent;
// 证据词汇：adapter 唯一的输出形式。
pub mod evidence;
// 额度的原始读数，尚未归一化。
pub mod quota;
// 额度告警：阈值、已宣布键与去重。
pub mod quota_alerts;
// 额度归一化：夹百分比、窗口 id、HMAC 账号标识、排序。
pub mod quota_normalizer;
// 读取节奏：轮询间隔与失败退避。
pub mod read_cadence;
// 报告组装：把快照、额度与账号拼成 UsageReport。
pub mod report_assembler;
// 回合事件：完成事件的生成与去重。
pub mod turn_events;
// 回合状态机：证据进，会话与回合出。
pub mod turn_state_machine;
// token 账本的记录单位。
pub mod usage_event;
// 按本地日历边界汇总历史用量。
pub mod usage_histogram;

pub use self::activity::*;
pub use self::agent::*;
pub use self::evidence::*;
pub use self::quota::*;
pub use self::usage_event::*;

pub use self::quota_alerts::*;
pub use self::quota_normalizer::*;
pub use self::read_cadence::*;
pub use self::report_assembler::*;
pub use self::turn_events::*;
pub use self::turn_state_machine::*;
