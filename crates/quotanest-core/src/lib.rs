//! QuotaNest 的领域层：领域规则 + 应用编排 + 端口接口。
//!
//! 两条不变量：
//! - **不做 IO**：这里不碰文件系统、网络、子进程、环境变量，`src/` 与 `tests/`
//!   都不许。[`domain`] 连异步运行时也不引；[`ports`] 与 [`application`] 允许用 tokio 的 time / sync / macros / rt，
//!   两条线的并发结构需要它们，但照样不碰文件系统、网络、子进程、环境变量。
//! - **不读时钟**：领域层不取当前时间，一律由调用方传入，测试才能钉住结果；
//!   应用层的「现在」只能来自 [`ports::Clock`]。
//!
//! 这两条靠验收脚本的 grep 守着，所以连注释里也不写那几个符号名。

pub mod application;
pub mod domain;
pub mod ports;
pub mod testing;
