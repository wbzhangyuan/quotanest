//! 桌面壳：托盘 + 三个窗口 + 控制面命令，外加一个把报告推给前端的出口。
//!
//! 依赖方向 `desktop → collector → core → protocol`，**反向一条都没有**：
//! collector 与 core 里 grep 不到 tauri。这一层和 `quotanest-cli` 是平级的两个宿主，
//! 装配走的是同一个 `assemble_collector`，只是多挂了一个 [`outlet::TauriOutlet`]。
//!
//! # 起来的顺序
//!
//! 1. `setup` 里**先把托盘装上**——装配要读配置、开存档、绑端口，用户完全来得及
//!    在这之前去点托盘；托盘必须在进程起来的第一时间就在。
//! 2. 装配与启动丢进一个后台任务。它**不许 panic、不许退出**：端口被占是最常见的
//!    失败（同一台机器上已经有一个 `quotanest serve` 或另一个桌面壳），那时托盘照常在，
//!    弹窗显示「没起来」，用户自己去关掉另一个。
//! 3. 装配成功后才 `manage` 状态。在那之前命令返回「尚未就绪」，见 `state.rs`。
//!
//! # 开发用的端口覆盖
//!
//! 环境变量 `QUOTANEST_PORT` 覆盖局域网出口的端口。**只有这一层读环境变量**，
//! 而且只为开发方便：本机已经跑着一个占住 47830 的 `quotanest serve` 时，
//! 桌面壳还能换个端口起来。

pub mod about;
pub mod annual_summary;
pub mod app_menu;
mod commands;
pub mod diagnostics;
pub mod gemini_bridge;
pub mod lan_peers;
pub mod notch_settings;
pub mod notifications;
mod outlet;
pub mod platform;
pub mod plugin_capabilities;
pub mod plugins;
pub mod pomodoro;
pub mod preferences;
pub mod presentations;
mod state;
pub mod system_monitor;
pub mod time_zone;
mod tray;
pub mod widget_settings;

// 控制面类型的 ts-rs 镜像。公开是为了 `tests/ts_export.rs` 能拿到它们，
// 以及以后别的宿主要复用同一份形状时不必再写一遍。
pub mod types;

// 窗口行为。公开是为了 `tests/tray_toggle.rs` 能钉住托盘双触发那条判定——
// 托盘点击在测试里模拟不了，能测的只有它背后的时间窗。
pub mod windows;

use std::sync::Arc;

use quotanest_collector::config::CollectorConfig;
use quotanest_collector::platform::host_name;
use quotanest_collector::wiring::{AssembleOptions, assemble_collector};
use quotanest_core::ports::Outlet;
use tauri::{AppHandle, Manager, RunEvent};

use crate::outlet::TauriOutlet;
use crate::state::DesktopState;
use crate::types::DesktopStatus;

/// 开发用：覆盖局域网出口端口的环境变量。
const PORT_ENV: &str = "QUOTANEST_PORT";

/// 进程的全部逻辑。`main.rs` 只调它。
pub fn run() {
    // 出口比 tauri 的 `App` 先造出来：它要当参数传进装配，而装配发生在 `setup` 之后。
    // `AppHandle` 在 `setup` 里回填，回填之前 publish 来的报告只存不推。
    let outlet = Arc::new(TauriOutlet::new());
    let setup_outlet = Arc::clone(&outlet);

    tauri::Builder::default()
        // macOS 冷启动 URL 可先于 Ready/setup 到达，待处理入口必须提前托管。
        .manage(diagnostics::Startup::default())
        .manage(widget_settings::PendingWidget::default())
        .manage(app_menu::PendingSettingsPage::default())
        .manage(notifications::NotificationHub::default())
        // 单实例插件必须第一个注册（插件自己的文档要求）。第二个实例什么都不做，
        // 只把已有进程的弹窗显示出来——采集端口与存档都是独占的，起两套没有意义。
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            for arg in &args {
                if let Some(kind) = widget_settings::parse_widget_url(arg) {
                    widget_settings::open(app, kind);
                    return;
                }
            }
            windows::show_popover(app);
        }))
        .plugin(tauri_plugin_positioner::init())
        .invoke_handler(tauri::generate_handler![
            plugins::plugin_list,
            plugins::plugin_inspect,
            plugins::plugin_install,
            plugins::plugin_load_directory,
            plugins::plugin_set_enabled,
            plugins::plugin_uninstall,
            plugins::plugin_open_directory,
            plugins::plugin_assets,
            plugins::plugin_call,
            platform::calendar_events,
            notch_settings::notch_status,
            notch_settings::set_notch_settings,
            notch_settings::set_application_behavior,
            notifications::notification_status,
            notifications::send_test_notification,
            notifications::set_notification_preferences,
            pomodoro::pomodoro_snapshot,
            pomodoro::pomodoro_action,
            commands::status,
            diagnostics::environment_check,
            commands::report_snapshot,
            commands::usage_histogram,
            commands::usage_history,
            commands::usage_speeds,
            commands::usage_annual,
            commands::lan_peers,
            commands::save_lan_peer,
            commands::remove_lan_peer,
            commands::test_lan_peer,
            commands::export_usage_csv,
            commands::export_usage_image,
            plugin_capabilities::plugin_capability,
            plugin_capabilities::plugin_authorize_event,
            commands::refresh,
            commands::open_main,
            commands::open_settings,
            windows::fit_popover_height,
            about::open_reference_repository,
            app_menu::pending_settings_page,
            commands::quit,
            preferences::desktop_settings,
            preferences::set_message_push,
            preferences::set_message_push_interval,
            preferences::set_warning_quota_percent,
            preferences::set_display_rules,
            preferences::set_menu_bar_summary,
            preferences::set_menu_bar_items,
            preferences::set_menu_bar_system_items,
            preferences::set_menu_bar_item_spacing,
            preferences::set_menu_bar_order,
            system_monitor::menu_bar_preview,
            preferences::set_menu_bar_network_length,
            preferences::set_popover_items,
            preferences::set_dashboard_items,
            preferences::set_disabled_agents,
            preferences::set_menu_bar_quota_period,
            preferences::set_time_zone,
            preferences::set_calendar_preferences,
            widget_settings::pending_widget,
            widget_settings::set_widget_preferences,
        ])
        .on_window_event(windows::on_window_event)
        .setup(move |app| {
            let handle = app.handle().clone();
            platform::apply_activation_policy(&handle, false);
            platform::install_application_menu(&handle)?;
            setup_outlet.attach(handle.clone());
            tray::build(&handle)?;
            preferences::initialize(&handle)?;
            plugins::initialize(&handle)?;
            notch_settings::initialize(&handle);
            presentations::start(handle.clone());

            let outlet = Arc::clone(&setup_outlet);
            tauri::async_runtime::spawn(async move { boot(handle, outlet).await });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("桌面壳构建不起来")
        .run(|app, event| {
            if matches!(event, RunEvent::Exit) {
                let _ = tauri::async_runtime::block_on(plugins::shutdown(app));
            }
            if matches!(event, RunEvent::Ready) {
                widget_settings::show_pending(app);
                if preferences::snapshot(app)
                    .preferences
                    .notch
                    .show_window_on_launch
                {
                    let _ = commands::show(app, windows::MAIN);
                }
            }
            platform::on_run_event(app, &event);
            // `code: None` 是「用户关掉了最后一个窗口」，托盘应用不该因此退出。
            // 「退出」按钮走的是 `AppHandle::exit(0)`，那时 `code` 是 `Some(0)`，放行。
            //
            // **只有「退出」按钮那条路会显式调 `assembly.stop()`**：SIGTERM、注销、强制退出
            // 都不经过这里；采纳 Dock 行为后，主界面或设置窗口打开、Dock 图标可见时，
            // ⌘Q 与 Dock 右键退出是否也绕开这里未经真机验证，见 docs/13 O-29。
            // 可以接受——`SqliteStore` 每个端口方法自己就是一个事务，方法返回时已经提交，
            // 存档不会落下半截；最坏是丢掉当时在途的那一轮采集结果，下次起来重读一遍就补回来了。
            if let RunEvent::ExitRequested {
                code: None, api, ..
            } = event
            {
                api.prevent_exit();
            }
        });
}

/// 装配并启动采集。失败只打日志加推一次状态，**不 panic、不退出**。
async fn boot(app: AppHandle, outlet: Arc<TauriOutlet>) {
    let config = match CollectorConfig::load() {
        Ok(config) => config,
        Err(error) => {
            return fail(
                &app,
                "无法载入本机配置。请检查个人目录下 .quotanest 的读写权限。",
                format!("读不出配置文件：{error}"),
            );
        }
    };

    let disabled_agents = {
        let preferences = app.state::<preferences::PreferencesState>();
        let value = preferences.value.lock().unwrap_or_else(|e| e.into_inner());
        value
            .disabled_agents
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
    };

    let mut options = AssembleOptions {
        extra_outlets: vec![Arc::clone(&outlet) as Arc<dyn Outlet>],
        disabled_agents,
        ..AssembleOptions::new(config, host_name())
    };
    if let Some(port) = port_override() {
        eprintln!("[desktop] {PORT_ENV} 覆盖端口为 {port}");
        options.port = port;
    }

    let assembly = match assemble_collector(options).await {
        Ok(assembly) => Arc::new(assembly),
        Err(error) => {
            return fail(
                &app,
                match &error {
                    quotanest_collector::wiring::AssembleError::Platform(_) => {
                        "无法定位当前用户目录。请用本机登录用户重新打开应用。"
                    }
                    quotanest_collector::wiring::AssembleError::Store(_) => {
                        "无法打开本地账本。请检查磁盘空间、数据目录权限及应用版本。"
                    }
                },
                format!("装配不起来：{error}"),
            );
        }
    };

    // 存档的两条线索走 stderr，与 `quotanest serve` 一致：账本忽然空了、
    // 或忽然从旧文件继承过来，只有这一行说得清。
    if let Some(corrupt) = assembly.corrupt_archive() {
        match &corrupt.backup {
            Some(path) => eprintln!(
                "[store] {}；旧文件已改名为 {}",
                corrupt.detail,
                path.display()
            ),
            None => eprintln!("[store] {}", corrupt.detail),
        }
    }
    if let Some(renamed) = assembly.imported_archive() {
        eprintln!("[store] 已从旧存档导入，原文件改名为 {}", renamed.display());
    }

    app.manage(DesktopState {
        assembly: Arc::clone(&assembly),
        outlet,
    });

    // 与设置保存共用偏好锁，避免启动和用户保存同时改阈值时次序颠倒。
    {
        let preferences = app.state::<preferences::PreferencesState>();
        let value = preferences.value.lock().unwrap_or_else(|e| e.into_inner());
        assembly
            .runtime()
            .set_quota_fetch_enabled(value.quota_fetch_enabled);
        assembly
            .runtime()
            .set_warning_quota_percent(value.warning_quota_percent);
        assembly
            .runtime()
            .set_warning_rules(preferences::warning_rules(&value));
        assembly
            .runtime()
            .set_quota_fetch_rules(preferences::quota_fetch_rules(&value), Some(60));
    }

    if let Err(error) = assembly.start().await {
        // 端口被占最常见：同一台机器上已经有一个 quotanest 在跑。
        return fail(
            &app,
            if error.summary == "OutletBindFailed" {
                "监听端口绑定失败。请确认没有其他 QuotaNest 实例占用端口，检查端口配置后重启。"
            } else {
                "采集服务启动失败。请退出并重新打开 QuotaNest。"
            },
            format!("主客户端起不来：{error}"),
        );
    }

    match assembly.bound_port() {
        Some(port) => eprintln!("[desktop] 采集已启动，局域网出口监听 {port}"),
        None => eprintln!("[desktop] 采集已启动"),
    }
    gemini_bridge::start(app.clone(), Arc::clone(&assembly));
    commands::push_status(&app);
}

/// 起不来时的收场：理由打到 stderr，前端收一份「什么都没起来」的状态。
fn fail(app: &AppHandle, hint: &'static str, reason: String) {
    let _ = app.state::<diagnostics::Startup>().failure.set(hint);
    eprintln!("[desktop] {reason}");
    commands::push_given_status(app, DesktopStatus::not_started());
}

/// 读 `QUOTANEST_PORT`。没设、或设了个不是数字的值都当没设。
fn port_override() -> Option<u32> {
    let raw = std::env::var(PORT_ENV).ok()?;
    match raw.trim().parse::<u32>() {
        Ok(port) => Some(port),
        Err(_) => {
            eprintln!("[desktop] {PORT_ENV} 不是端口号（收到 \"{raw}\"），按默认端口起");
            None
        }
    }
}
