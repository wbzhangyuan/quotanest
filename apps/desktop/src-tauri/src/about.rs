//! 关于页只打开随应用维护的参考项目，不接收任意外部地址。
use serde::Deserialize;

#[derive(Deserialize)]
struct ReferenceProject {
    id: String,
    url: String,
}

pub fn reference_repository_url(id: &str) -> Result<String, String> {
    let projects: Vec<ReferenceProject> =
        serde_json::from_str(include_str!("../../src/lib/open-source-projects.json"))
            .map_err(|e| format!("参考项目清单不可读取：{e}"))?;
    projects
        .into_iter()
        .find(|project| project.id == id)
        .map(|project| project.url)
        .ok_or_else(|| "未找到该参考项目".into())
}

#[tauri::command]
pub async fn open_reference_repository(id: String) -> Result<(), String> {
    let url = reference_repository_url(&id)?;
    tauri::async_runtime::spawn_blocking(move || crate::platform::open_repository_url(&url))
        .await
        .map_err(|e| format!("打开仓库失败：{e}"))?
}
