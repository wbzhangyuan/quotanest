//! tauri 托管的那一份状态。
//!
//! 它在装配跑完之后才被 `manage` 进去，所以**命令必须先问「托管了没有」**：
//! 托盘在进程起来的第一时间就出现，而装配要读配置、开存档、绑端口，
//! 用户完全来得及在这之前点开弹窗。没托管时命令返回「尚未就绪」，不是 panic。

use std::sync::Arc;

use quotanest_collector::wiring::CollectorAssembly;

use crate::outlet::TauriOutlet;

pub struct DesktopState {
    /// 装配出来的一整套：控制面走 `assembly.runtime()`，退出走 `assembly.stop()`。
    pub assembly: Arc<CollectorAssembly>,

    /// 挂在装配里的那个出口句柄，弹窗要从它取最近一份报告与主客户端名。
    pub outlet: Arc<TauriOutlet>,
}
