//! 旧番茄钟 IPC 与类型导出的兼容入口；运行逻辑在独立插件后台。
use tauri::AppHandle;
pub use zyglance_pomodoro::{
    Archive, PomodoroAction, PomodoroPhase, PomodoroRecord, PomodoroRun, PomodoroSnapshot, Timer,
    persist,
};

#[tauri::command]
pub async fn pomodoro_snapshot(app: AppHandle) -> Result<PomodoroSnapshot, String> {
    let value = crate::plugins::plugin_call(
        app,
        "pomodoro".into(),
        "snapshot".into(),
        serde_json::Value::Null,
    )
    .await?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}
#[tauri::command]
pub async fn pomodoro_action(
    app: AppHandle,
    action: PomodoroAction,
) -> Result<PomodoroSnapshot, String> {
    let value = crate::plugins::plugin_call(
        app,
        "pomodoro".into(),
        "action".into(),
        serde_json::json!({"action":action}),
    )
    .await?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}
