//! OpenCode 活动采集：支持新版 SQLite（`opencode.db`）与旧版 JSON 存储
//! （`storage/message/**/*.json`）。

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult, ReadOffset,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Map, Value};

use crate::agents::json::{basename, int_of, object_of, stem, text_of, trim};
use crate::recipes::{JsonDocument, JsonSnapshotActivity};

/// 将 OpenCode 单条 `message.data` JSON（来自 SQLite 或旧 JSON 文件）翻译成证据。
pub fn translate_opencode_message(
    source: &str,
    message_id: &str,
    session_id: &str,
    created_ms: i64,
    data: &Map<String, Value>,
    session_title: Option<&str>,
    session_dir: Option<&str>,
) -> Vec<Evidence> {
    let at = millis_to_utc(created_ms).unwrap_or_else(Utc::now);
    let mut evidence = Vec::new();
    let emit = |kind: EvidenceKind| Evidence {
        session_id: session_id.to_string(),
        at,
        is_sidechain: false,
        kind,
    };

    if session_title.is_some() || session_dir.is_some() {
        let title = session_title
            .map(trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let workspace = session_dir
            .map(basename)
            .filter(|w| !w.is_empty())
            .map(str::to_string);
        if title.is_some() || workspace.is_some() {
            evidence.push(emit(EvidenceKind::SessionMeta {
                title,
                workspace,
                model: None,
                entrypoint: Some("opencode".to_string()),
            }));
        }
    }

    let role = data.get("role").and_then(Value::as_str);
    if role == Some("user") {
        evidence.push(emit(EvidenceKind::TurnStarted {
            turn_id: message_id.to_string(),
        }));
        return evidence;
    }
    if role != Some("assistant") {
        return evidence;
    }

    let model = text_of(data.get("modelID"))
        .or_else(|| text_of(data.get("model")))
        .map(|m| trim(&m).to_string())
        .filter(|m| !m.is_empty());
    if let Some(model_name) = model.as_ref() {
        evidence.push(emit(EvidenceKind::SessionMeta {
            title: None,
            workspace: None,
            model: Some(model_name.clone()),
            entrypoint: None,
        }));
    }

    if let Some(tokens) = object_of(data.get("tokens")) {
        let input = int_of(tokens.get("input"));
        let output = int_of(tokens.get("output")).saturating_add(int_of(tokens.get("reasoning")));
        let cache = object_of(tokens.get("cache"));
        let cache_read = cache
            .map(|c| int_of(c.get("read")))
            .unwrap_or_else(|| int_of(tokens.get("cacheRead")));
        let cache_write = cache
            .map(|c| int_of(c.get("write")))
            .unwrap_or_else(|| int_of(tokens.get("cacheWrite")));
        let total = input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write);
        if total > 0 {
            evidence.push(emit(EvidenceKind::TokensUsed {
                source: source.to_string(),
                key: format!("m:{session_id}:{message_id}"),
                model: model.unwrap_or_else(|| "opencode".to_string()),
                input,
                output,
                cache_read,
                cache_write,
            }));
        }
    }

    let completed = object_of(data.get("time"))
        .and_then(|t| t.get("completed"))
        .and_then(Value::as_i64);
    if completed.is_some() {
        evidence.push(emit(EvidenceKind::TurnCompleted { message: None }));
    }

    evidence
}

fn translate_legacy_json(doc: &JsonDocument) -> Vec<Evidence> {
    let Some(obj) = doc.json.as_object() else {
        return Vec::new();
    };
    let msg_id = text_of(obj.get("id")).unwrap_or_else(|| stem(&doc.path));
    let session_id = text_of(obj.get("sessionID"))
        .or_else(|| text_of(obj.get("sessionId")))
        .unwrap_or_else(|| stem(&doc.path));
    let created = object_of(obj.get("time"))
        .and_then(|t| t.get("created"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| doc.modified.timestamp_millis());
    translate_opencode_message(&doc.path, &msg_id, &session_id, created, obj, None, None)
}

fn millis_to_utc(ms: i64) -> Option<DateTime<Utc>> {
    if ms <= 0 {
        return None;
    }
    // 兼容秒级与毫秒级时间戳。
    if ms < 10_000_000_000 {
        DateTime::from_timestamp(ms, 0)
    } else {
        DateTime::from_timestamp_millis(ms)
    }
}

/// OpenCode 活动采集能力：组合只读 SQLite 读取与旧版 JSON 目录扫描。
pub struct OpenCodeActivity {
    platform: Arc<dyn Platform>,
    watched: Vec<String>,
    db_path: Option<String>,
    legacy_json: Option<JsonSnapshotActivity>,
}

impl OpenCodeActivity {
    pub fn new(
        platform: Arc<dyn Platform>,
        data_dir: String,
        db_path: Option<String>,
        legacy_dir: Option<String>,
    ) -> Self {
        let mut watched = vec![data_dir];
        let legacy_json = legacy_dir.map(|dir| {
            watched.push(dir.clone());
            JsonSnapshotActivity::new(platform.clone(), vec![dir], Arc::new(translate_legacy_json))
        });
        Self {
            platform,
            watched,
            db_path,
            legacy_json,
        }
    }

    async fn collect_sqlite(
        &self,
        db_path: &str,
        offset_of: OffsetLookup<'_>,
    ) -> Option<ActivityBatch> {
        let stat = self.platform.fs().stat(db_path).await?;
        let wal_path = format!("{db_path}-wal");
        let wal_stat = self.platform.fs().stat(&wal_path).await;
        let effective_modified = match wal_stat.as_ref() {
            Some(wal) if wal.modified > stat.modified => wal.modified,
            _ => stat.modified,
        };
        let effective_size = stat
            .size
            .saturating_add(wal_stat.as_ref().map_or(0, |wal| wal.size));

        let stored = offset_of(db_path);
        if let Some(ref prev) = stored
            && prev.size == Some(effective_size)
            && prev.modified == Some(effective_modified)
        {
            return None;
        }
        let since_updated = stored.as_ref().map_or(0i64, |o| o.bytes as i64);
        let path_owned = db_path.to_string();

        let result =
            tokio::task::spawn_blocking(move || read_opencode_db_rows(&path_owned, since_updated))
                .await
                .ok()??;

        let (evidence, max_updated) = result;
        let next_cursor = max_updated.max(since_updated).max(0) as u64;
        let mut offsets = BTreeMap::new();
        offsets.insert(
            db_path.to_string(),
            ReadOffset {
                bytes: next_cursor,
                size: Some(effective_size),
                modified: Some(effective_modified),
                identity: stat.identity,
                state: None,
            },
        );
        Some(ActivityBatch {
            evidence,
            offsets,
            reset_sources: Vec::new(),
        })
    }
}

/// 从只读 `opencode.db` 增量读取更新时间戳不早于 `since_updated` 的消息行。
pub fn read_opencode_db_rows(db_path: &str, since_updated: i64) -> Option<(Vec<Evidence>, i64)> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    let mut stmt = conn
        .prepare(
            "SELECT m.id, m.session_id, m.time_created, m.time_updated, m.data, s.title, s.directory
             FROM message m
             LEFT JOIN session s ON s.id = m.session_id
             WHERE m.time_updated >= ?1
             ORDER BY m.time_updated ASC, m.id ASC",
        )
        .ok()?;
    let rows = stmt
        .query_map([since_updated], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })
        .ok()?;

    let mut evidence = Vec::new();
    let mut max_updated = since_updated;
    for row in rows.flatten() {
        let (msg_id, session_id, created, updated, raw_data, title, directory) = row;
        if updated > max_updated {
            max_updated = updated;
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw_data) else {
            continue;
        };
        evidence.extend(translate_opencode_message(
            db_path,
            &msg_id,
            &session_id,
            created,
            &map,
            title.as_deref(),
            directory.as_deref(),
        ));
    }
    Some((evidence, max_updated))
}

#[async_trait]
impl ActivityCapability for OpenCodeActivity {
    fn watched_directories(&self) -> &[String] {
        &self.watched
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        let mut combined = ActivityBatch::default();
        if let Some(ref db_path) = self.db_path
            && let Some(batch) = self.collect_sqlite(db_path, offset_of).await
        {
            combined.evidence.extend(batch.evidence);
            combined.offsets.extend(batch.offsets);
            combined.reset_sources.extend(batch.reset_sources);
        }
        if let Some(ref legacy) = self.legacy_json {
            let batch = legacy.collect(now, offset_of).await?;
            combined.evidence.extend(batch.evidence);
            combined.offsets.extend(batch.offsets);
            combined.reset_sources.extend(batch.reset_sources);
        }
        Ok(combined)
    }

    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        if let Some(ref db_path) = self.db_path
            && let Some(batch) = self.collect_sqlite(db_path, offset_of).await
            && !emit(batch)
        {
            return Ok(());
        }
        if let Some(ref legacy) = self.legacy_json {
            legacy.collect_stream(now, offset_of, emit).await?;
        }
        Ok(())
    }
}
