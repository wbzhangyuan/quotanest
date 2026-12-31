//! JSON 快照活动配方：面向把整场会话写成单个 `.json` 文件的 Agent
//! （如 Gemini CLI、Cline、Roo Code、Amp、Qwen Code、OpenCode 旧存储）。
//!
//! 配方通过 `Platform::fs()` 扫描目录，利用游标里的 `(size, modified, identity)` 跳过未变文件；
//! 当文件发生变化时，如果此前已读过则将其放进 `reset_sources` 触发账本先撤回再重写，
//! 保证整个 JSON 文件里所有事件幂等入账、不重复计费。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::Evidence;
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult, ReadOffset,
};
use serde_json::Value;

/// 单份 JSON 快照记录。
pub struct JsonDocument {
    /// 文件绝对路径，用作 `TokensUsed::source` 与撤回键。
    pub path: String,
    /// 解码后的 JSON 根节点。
    pub json: Value,
    /// 文件最后修改时间（优先用于缺少内部时间戳的记录兜底）。
    pub modified: DateTime<Utc>,
    /// 本轮采集时间。
    pub now: DateTime<Utc>,
}

/// 将整份 JSON 文档翻译为证据列表的纯回调。
pub type TranslateDocument = Arc<dyn Fn(&JsonDocument) -> Vec<Evidence> + Send + Sync>;

/// 决定接受哪些文件路径的回调。
pub type AcceptsJsonPath = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// 单份 JSON 文件上限（32 MiB），防止异常巨文件撑爆内存。
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;

fn default_accepts_json(path: &str) -> bool {
    path.ends_with(".json")
}

/// 面向完整 JSON 会话文件的通用 `ActivityCapability`。
pub struct JsonSnapshotActivity {
    platform: Arc<dyn Platform>,
    roots: Vec<String>,
    translate: TranslateDocument,
    accepts: AcceptsJsonPath,
}

impl JsonSnapshotActivity {
    /// 构造默认只接收 `.json` 的快照采集器。
    pub fn new(
        platform: Arc<dyn Platform>,
        roots: Vec<String>,
        translate: TranslateDocument,
    ) -> Self {
        Self {
            platform,
            roots,
            translate,
            accepts: Arc::new(default_accepts_json),
        }
    }

    /// 指定路径过滤器。
    pub fn with_accepts(mut self, accepts: AcceptsJsonPath) -> Self {
        self.accepts = accepts;
        self
    }
}

#[async_trait]
impl ActivityCapability for JsonSnapshotActivity {
    fn watched_directories(&self) -> &[String] {
        &self.roots
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        let mut combined = ActivityBatch::default();
        self.collect_stream(now, offset_of, &mut |batch| {
            combined.evidence.extend(batch.evidence);
            combined.offsets.extend(batch.offsets);
            combined.reset_sources.extend(batch.reset_sources);
            true
        })
        .await?;
        Ok(combined)
    }

    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        let fs = self.platform.fs();
        let mut paths = BTreeSet::new();
        for root in &self.roots {
            if let Ok(entries) = fs.list(root, true).await {
                for path in entries {
                    if (self.accepts)(&path) {
                        paths.insert(path);
                    }
                }
            }
        }

        for path in paths {
            let Some(stat) = fs.stat(&path).await else {
                continue;
            };
            if stat.is_directory || stat.size == 0 || stat.size > MAX_JSON_BYTES {
                continue;
            }
            let stored = offset_of(&path);
            if let Some(ref previous) = stored
                && previous.bytes == stat.size
                && previous.size == Some(stat.size)
                && previous.modified == Some(stat.modified)
                && (previous.identity.is_none() || previous.identity == stat.identity)
            {
                continue;
            }

            let Ok(raw) = fs.read_as_string(&path).await else {
                continue;
            };
            let Ok(json) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let doc = JsonDocument {
                path: path.clone(),
                json,
                modified: stat.modified,
                now,
            };
            let evidence = (self.translate)(&doc);
            let mut offsets = BTreeMap::new();
            offsets.insert(
                path.clone(),
                ReadOffset {
                    bytes: stat.size,
                    size: Some(stat.size),
                    modified: Some(stat.modified),
                    identity: stat.identity,
                    state: None,
                },
            );
            let reset_sources = if stored.is_some() {
                vec![path]
            } else {
                Vec::new()
            };
            if !emit(ActivityBatch {
                evidence,
                offsets,
                reset_sources,
            }) {
                break;
            }
        }
        Ok(())
    }
}
