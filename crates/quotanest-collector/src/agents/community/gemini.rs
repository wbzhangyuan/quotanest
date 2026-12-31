//! Gemini CLI 与 Qwen Code 聊天 JSON 快照翻译器（`<home>/tmp/*/chats/*.json`）。

use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use serde_json::Value;

use crate::agents::json::{int_of, object_of, stem, text_of, time_of, trim};
use crate::recipes::JsonDocument;

/// 仅接收 `.../chats/*.json` 聊天文件。
pub fn accepts_chat_json(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized.contains("/chats/") && normalized.ends_with(".json")
}

/// 翻译 Gemini CLI / Qwen Code 单份会话 JSON 文件。
pub fn translate_gemini_chat_doc(default_model: &str, doc: &JsonDocument) -> Vec<Evidence> {
    let Some(root) = doc.json.as_object() else {
        return Vec::new();
    };
    let session_id = text_of(root.get("sessionId"))
        .or_else(|| text_of(root.get("session_id")))
        .unwrap_or_else(|| stem(&doc.path));
    let Some(messages) = root.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut evidence = Vec::new();
    for (idx, item) in messages.iter().enumerate() {
        let Some(msg) = item.as_object() else {
            continue;
        };
        let at: DateTime<Utc> = time_of(msg.get("timestamp")).unwrap_or(doc.modified);
        let msg_type = msg.get("type").and_then(Value::as_str).unwrap_or("");
        if msg_type == "user" {
            let title = text_of(msg.get("content"))
                .map(|t| trim(&t).to_string())
                .filter(|t| !t.is_empty());
            if title.is_some() {
                evidence.push(Evidence {
                    session_id: session_id.clone(),
                    at,
                    is_sidechain: false,
                    kind: EvidenceKind::SessionMeta {
                        title,
                        workspace: None,
                        model: None,
                        entrypoint: None,
                    },
                });
            }
            continue;
        }

        let Some(tokens) = object_of(msg.get("tokens")) else {
            continue;
        };
        let input = int_of(tokens.get("input"));
        let output = int_of(tokens.get("output")).saturating_add(int_of(tokens.get("thoughts")));
        let cache_read = int_of(tokens.get("cached"));
        let cache_write = int_of(tokens.get("cacheWrite")).max(int_of(tokens.get("cache_write")));
        // Gemini CLI 的 `input` 包含 `cached` 时扣除以免双计。
        let normalized_input = if input >= cache_read {
            input - cache_read
        } else {
            input
        };
        let total = normalized_input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        if total == 0 {
            continue;
        }
        let model = text_of(msg.get("model"))
            .map(|m| trim(&m).to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| default_model.to_string());
        let key = text_of(msg.get("id"))
            .map(|id| format!("m:{session_id}:{id}"))
            .unwrap_or_else(|| format!("i:{session_id}:{idx}"));
        evidence.push(Evidence {
            session_id: session_id.clone(),
            at,
            is_sidechain: false,
            kind: EvidenceKind::TokensUsed {
                source: doc.path.clone(),
                key,
                model,
                input: normalized_input,
                output,
                cache_read,
                cache_write,
            },
        });
    }
    evidence
}
