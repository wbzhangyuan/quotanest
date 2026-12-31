//! 端口的假实现，供 core 自身与以后 server 包的测试用。
//!
//! **不做 feature 门控**，理由有二：
//! core 自己的用例是 `tests/` 下的集成测试，看不见 `#[cfg(test)]` 的东西；
//! server 包的测试也要用同一份假实现，跨 crate 更看不见。生产代码不引用它，
//! 链接时自然不会进最终产物。
//!
//! 时钟的两个假实现在 [`clock`]：[`TokioClock`] 跟着运行时时钟走（`start_paused`
//! 的虚拟时间驱动它），[`FixedClock`] 的「现在」纹丝不动。生产的时钟实现不在这里，
//! 在 server 的 `platform/clock.rs`，它直接读墙钟。

// 时钟的假实现。它曾经住在 `ports/` 里、生产与测试共用，但「基准时刻加单调增量」
// 是为虚拟时间设计的语义，派生出来的墙钟不跟随系统时间校正，不该进生产。
pub mod clock;
// 各端口的假实现（E2 卡填；真要拆成几个文件由 E2 定，届时在这里加模块声明）。
pub mod fakes;
// 各测试文件共用的造数据帮手：虚拟时间起点、证据序列。
pub mod fixtures;
// 包一层 MemoryStore、在指定方法上挂回调的 Store，供调度器类用例观测调用序列。
pub mod hooked_store;
// Store 端口的契约测试：任何实现都要给出同样答案的那部分用例，取 `&dyn Store` 跑。
pub mod store_contract;

pub use self::clock::*;
pub use self::fakes::*;
pub use self::fixtures::*;
pub use self::hooked_store::*;
