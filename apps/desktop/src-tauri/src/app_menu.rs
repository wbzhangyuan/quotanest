//! 中文原生应用菜单与设置页直达；复用既有窗口和退出流程。
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager,
    menu::{
        HELP_SUBMENU_ID, Menu, MenuItem, PredefinedMenuItem as Native, Submenu, WINDOW_SUBMENU_ID,
    },
};

pub const SETTINGS_PAGES: [(&str, &str); 9] = [
    ("general", "通用"),
    ("account", "账号管理"),
    (
        "menu",
        if crate::platform::IS_MAC {
            "菜单栏"
        } else {
            "任务栏"
        },
    ),
    ("popover", "弹窗"),
    ("dashboard", "主界面"),
    ("notifications", "预警与通知"),
    ("plugins", "插件管理"),
    ("environment", "环境检测"),
    ("about", "关于"),
];

#[derive(Default)]
pub struct PendingSettingsPage(Mutex<Option<String>>);

pub fn settings_page(id: &str) -> Option<&str> {
    id.strip_prefix("settings:")
        .filter(|page| SETTINGS_PAGES.iter().any(|(value, _)| value == page))
}

fn open_settings(app: &AppHandle, page: &str) -> Result<(), String> {
    *app.state::<PendingSettingsPage>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(page.into());
    crate::commands::show(app, crate::windows::SETTINGS)?;
    app.emit_to(crate::windows::SETTINGS, "settings-navigate", page)
        .map_err(|error| error.to_string())
}

/// 前端订阅后补读，避免首次加载前的菜单事件丢失。
#[tauri::command]
pub async fn pending_settings_page(app: AppHandle) -> Option<String> {
    app.state::<PendingSettingsPage>()
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let about = MenuItem::with_id(app, "settings:about", "关于 QuotaNest", true, None::<&str>)?;
    let general = MenuItem::with_id(app, "settings:general", "设置…", true, Some("CmdOrCtrl+,"))?;
    let quit = MenuItem::with_id(app, "app:quit", "退出 QuotaNest", true, Some("CmdOrCtrl+Q"))?;
    let main = MenuItem::with_id(app, "app:main", "打开主界面", true, None::<&str>)?;
    let app_menu = Submenu::with_items(
        app,
        "QuotaNest",
        true,
        &[
            &about,
            &Native::separator(app)?,
            &general,
            &Native::separator(app)?,
            &Native::services(app, Some("服务"))?,
            &Native::separator(app)?,
            &Native::hide(app, Some("隐藏 QuotaNest"))?,
            &Native::hide_others(app, Some("隐藏其他应用"))?,
            &Native::show_all(app, Some("显示全部"))?,
            &Native::separator(app)?,
            &quit,
        ],
    )?;
    let file = Submenu::with_items(
        app,
        "文件",
        true,
        &[
            &main,
            &Native::separator(app)?,
            &Native::close_window(app, Some("关闭窗口"))?,
        ],
    )?;
    let edit = Submenu::with_items(
        app,
        "编辑",
        true,
        &[
            &Native::undo(app, Some("撤销"))?,
            &Native::redo(app, Some("重做"))?,
            &Native::separator(app)?,
            &Native::cut(app, Some("剪切"))?,
            &Native::copy(app, Some("复制"))?,
            &Native::paste(app, Some("粘贴"))?,
            &Native::select_all(app, Some("全选"))?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "显示",
        true,
        &[&Native::fullscreen(app, Some("切换全屏"))?],
    )?;
    let window = Submenu::with_id_and_items(
        app,
        WINDOW_SUBMENU_ID,
        "窗口",
        true,
        &[
            &Native::minimize(app, Some("最小化"))?,
            &Native::maximize(app, Some("缩放"))?,
            &Native::separator(app)?,
            &Native::close_window(app, Some("关闭窗口"))?,
        ],
    )?;
    let settings = Submenu::new(app, "设置", true)?;
    for (id, label) in SETTINGS_PAGES {
        settings.append(&MenuItem::with_id(
            app,
            format!("settings:{id}"),
            label,
            true,
            None::<&str>,
        )?)?;
    }
    let help = Submenu::with_id_and_items(app, HELP_SUBMENU_ID, "帮助", true, &[&about])?;
    app.set_menu(Menu::with_items(
        app,
        &[&app_menu, &file, &edit, &view, &window, &settings, &help],
    )?)?;
    app.on_menu_event(|app, event| {
        let id = event.id().as_ref();
        let result = if let Some(page) = settings_page(id) {
            open_settings(app, page)
        } else if id == "app:main" {
            crate::commands::show(app, crate::windows::MAIN)
        } else if id == "app:quit" {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = crate::commands::quit(app).await;
            });
            Ok(())
        } else {
            Ok(())
        };
        if let Err(error) = result {
            eprintln!("[menu] 菜单操作失败：{error}");
        }
    });
    Ok(())
}
