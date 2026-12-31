//! Cline 与 Roo Code 任务文件翻译器（`globalStorage/<ext>/tasks/<taskId>/ui_messages.json`）。

use std::sync::Arc;

use chrono::DateTime;
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::Platform;
use serde_json::Value;

use crate::agents::json::{int_of, stem, text_of, trim};
use crate::recipes::JsonDocument;

/// 仅接收 `.../tasks/<taskId>/ui_messages.json`。
pub fn accepts_vscode_ui_messages(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.ends_with("/ui_messages.json")
}

/// 枚举 VS Code / Cursor / Windsurf 的 `globalStorage/<extension_id>/tasks` 候选路径。
pub fn vscode_extension_task_roots(
    platform: &Arc<dyn Platform>,
    extension_id: &str,
) -> Vec<String> {
    let paths = platform.paths();
    let editors = ["Code", "Code - Insiders", "Cursor", "Windsurf", "VSCodium"];
    let mut roots = Vec::new();
    for editor in editors {
        roots.push(paths.join(&[
            paths.home(),
            "Library",
            "Application Support",
            editor,
            "User",
            "globalStorage",
            extension_id,
            "tasks",
        ]));
        roots.push(paths.join(&[
            paths.home(),
            ".config",
            editor,
            "User",
            "globalStorage",
            extension_id,
            "tasks",
        ]));
        if let Some(appdata) = platform.environment().get("APPDATA")
            && !appdata.is_empty()
        {
            roots.push(paths.join(&[
                appdata,
                editor,
                "User",
                "globalStorage",
                extension_id,
                "tasks",
            ]));
        }
    }
    roots
}

fn task_id_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if let Some(prefix) = normalized.strip_suffix("/ui_messages.json")
        && let Some(task_id) = prefix.rsplit('/').next()
        && !task_id.is_empty()
    {
        return task_id.to_string();
    }
    stem(path)
}

/// 翻译 Cline / Roo Code 的 `ui_messages.json`（每条 `say == "api_req_started"` 含嵌套 JSON 统计）。
pub fn translate_vscode_task_doc(default_model: &str, doc: &JsonDocument) -> Vec<Evidence> {
    let Some(items) = doc.json.as_array() else {
        return Vec::new();
    };
    let session_id = task_id_of(&doc.path);
    let mut evidence = Vec::new();

    for (idx, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        if obj.get("say").and_then(Value::as_str) != Some("api_req_started") {
            continue;
        }
        let Some(raw_text) = obj.get("text").and_then(Value::as_str) else {
            continue;
        };
        let Ok(Value::Object(payload)) = serde_json::from_str::<Value>(raw_text) else {
            continue;
        };
        let input = int_of(payload.get("tokensIn"));
        let output = int_of(payload.get("tokensOut"));
        let cache_read = int_of(payload.get("cacheReads"));
        let cache_write = int_of(payload.get("cacheWrites"));
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        if total == 0 {
            continue;
        }
        let at = obj
            .get("ts")
            .and_then(Value::as_i64)
            .and_then(DateTime::from_timestamp_millis)
            .unwrap_or(doc.modified);
        let model = text_of(payload.get("model"))
            .or_else(|| text_of(payload.get("apiProtocol")))
            .map(|m| trim(&m).to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| default_model.to_string());

        evidence.push(Evidence {
            session_id: session_id.clone(),
            at,
            is_sidechain: false,
            kind: EvidenceKind::TokensUsed {
                source: doc.path.clone(),
                key: format!("t:{session_id}:{idx}"),
                model,
                input,
                output,
                cache_read,
                cache_write,
            },
        });
    }
    evidence
}
