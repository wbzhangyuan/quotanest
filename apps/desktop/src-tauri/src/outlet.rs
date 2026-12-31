//! `TauriOutlet`：core 的 [`Outlet`] 端口在桌面壳这一侧的实现。
//!
//! 它只做两件事——**把报告与事件转成前端事件**，以及**留住最近一份报告**，
//! 好让弹窗每次打开时不必等下一轮采集。判断一概不做，和局域网出口是同一个位置。
//!
//! # 回调里不许碰运行时
//!
//! [`Outlet`] 的文档写死了一条禁令：`start` / `stop` / `publish` / `emit` 都可能在
//! `Runtime` 持着生命周期锁时被调用，实现里**不得反过来调** `Runtime` 的
//! `start` / `stop`，同步方法里 `block_on` 它们也不行。
//! 所以这里一个 `await` 都没有、一次 `block_on` 都没有：全部是存一份值加一次 `emit`。
//!
//! # 不许给 tauri 开 `tracing` feature
//!
//! `Emitter::emit` 平时是「排进 webview 的队列就返回」，不等 UI 线程。
//! 但 tauri 的 `tracing` feature 会把 `eval_script` 那条路改成**同步等主线程回包**，
//! 于是 [`Outlet::publish`] 会顶着调度器的 publish 锁去等 UI 线程——
//! webview 正忙（或正好在等这把锁背后的数据）时，活动线与额度线一起卡住。
//! 这条出口的「不阻塞」是靠 `emit` 异步这一点撑着的，`Cargo.toml` 里
//! tauri 的 features 是 `tray-icon`、`image-png`（workspace 级）与
//! `macos-private-api`（crate 级），不许再加 `tracing`。
//!
//! # 锁只罩着赋值
//!
//! 两把锁都是 `std::sync::Mutex`，且**取完值就放**：`emit` 会走进 tauri 的 IPC，
//! 把它留在临界区里没有好处。整份出口没有跨 `await` 持锁的地方。
//!
//! 锁一律 `unwrap_or_else(|poisoned| poisoned.into_inner())`，与 core 的调度器同一条规矩：
//! 中毒是「某处 panic 过」的后遗症，而默认行为是此后每次 `lock()` 都失败——
//! 那等于让一次 panic 永久废掉这个出口，连带把采集线拖死。坏过一次也要接着用。

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use async_trait::async_trait;
use quotanest_core::ports::{Outlet, OutletContext, OutletStatus, PortResult};
use quotanest_protocol::messages::HudEvent;
use quotanest_protocol::models::UsageReport;
use tauri::{AppHandle, Emitter};
use tokio::sync::broadcast;

/// 出口 id，与配置里 `outlet_config` 的键对应。
pub const OUTLET_ID: &str = "tauri";

/// 每采集到一份报告推一次，载荷是 [`crate::types::DesktopReport`]：报告加当前账号窗口。
pub const EVENT_REPORT: &str = "report";

/// 每产生一条 HUD 事件推一次，载荷是 `HudEvent`。
pub const EVENT_EVENT: &str = "event";

/// 控制面状态变化时推一次，载荷是 [`crate::types::DesktopStatus`]。
///
/// 出口自己不推它——状态是 `Runtime` 的事，由命令那一层推，见 `commands.rs`。
pub const EVENT_STATUS: &str = "status";

/// 状态广播的容量。订阅者只是诊断用途，慢订阅者被落下也无妨。
const STATUS_CAPACITY: usize = 8;

/// 取一把不怕中毒的锁，理由见模块文档「锁只罩着赋值」。
fn guarded<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct TauriOutlet {
    /// 在 `setup` 里注入。出口是先于 tauri 的 `App` 构造出来的
    /// （它要当参数传进装配），所以句柄只能后补。
    app: OnceLock<AppHandle>,

    /// 最近一份报告。弹窗打开时先问它，问不到才等下一轮。
    latest: Mutex<Option<Arc<UsageReport>>>,

    /// [`Outlet::start`] 从 [`OutletContext`] 里记下来的主客户端名，弹窗头部要显示。
    /// `start` 之前是空串。
    server_name: Mutex<String>,

    /// 端口要求的状态流。起停各发一次，其余时候不发。
    status: broadcast::Sender<OutletStatus>,
}

impl TauriOutlet {
    pub fn new() -> Self {
        let (status, _) = broadcast::channel(STATUS_CAPACITY);
        Self {
            app: OnceLock::new(),
            latest: Mutex::new(None),
            server_name: Mutex::new(String::new()),
            status,
        }
    }

    /// 注入 tauri 的句柄。只认第一次，重复调用直接忽略。
    pub fn attach(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    /// 最近一份报告；还没采集到时是 `None`。
    pub fn latest_report(&self) -> Option<Arc<UsageReport>> {
        guarded(&self.latest).clone()
    }

    /// [`Outlet::start`] 记下的主客户端名；`start` 之前是空串。
    pub fn server_name(&self) -> String {
        guarded(&self.server_name).clone()
    }

    /// 往前端推一条事件。
    ///
    /// 句柄没注入时静默丢掉。这是**兜底分支，正常路径不可达**：
    /// [`TauriOutlet::attach`] 发生在 `setup` 里，而装配是 `setup` 之后才 spawn 的，
    /// 第一次 `publish` 到来时句柄一定已经在了。
    fn push<S: serde::Serialize + Clone>(&self, event: &str, payload: S) {
        if let Some(app) = self.app.get() {
            let _ = app.emit(event, payload);
        }
    }
}

impl Default for TauriOutlet {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Outlet for TauriOutlet {
    fn id(&self) -> &str {
        OUTLET_ID
    }

    async fn start(&self, context: OutletContext) -> PortResult<()> {
        *guarded(&self.server_name) = context.server_name;
        let _ = self.status.send(OutletStatus::new(OUTLET_ID));
        Ok(())
    }

    fn publish(&self, report: Arc<UsageReport>) {
        {
            *guarded(&self.latest) = Some(Arc::clone(&report));
        }
        // 前端收到的是报告加 core 派生的「当前账号窗口」，派生是纯计算、不阻塞。
        self.push(
            EVENT_REPORT,
            crate::types::DesktopReport::from_report(&report),
        );
    }

    fn emit(&self, event: HudEvent) {
        self.push(EVENT_EVENT, event.clone());
        // 不阻塞 Outlet：转交异步任务由宿主通知中心决定是否派发系统通知。
        if let Some(app) = self.app.get() {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::notifications::handle_hud_event(handle, event).await;
            });
        }
    }

    fn status(&self) -> broadcast::Receiver<OutletStatus> {
        self.status.subscribe()
    }

    async fn stop(&self) -> PortResult<()> {
        let _ = self.status.send(OutletStatus::new(OUTLET_ID));
        Ok(())
    }
}
