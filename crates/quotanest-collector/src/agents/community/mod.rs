//! 其余 12 家主流 AI 编码 Agent 适配器集合：
//! Gemini CLI、Kimi CLI、DeepSeek、GLM / ZCode、Cline、Roo Code、
//! Goose、Kiro、Amp、Factory Droid、Qwen Code、Windsurf。
//!
//! 每个适配器坚持「反误报探测」：仅在存在可执行文件、应用包、真实会话目录或有效凭据时
//! 报告已安装，不因孤立 `hooks.json` 或 `skills/` 目录误报。

pub mod gemini;
pub mod generic_jsonl;
pub mod quotas;
pub mod vscode_tasks;

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::{AgentInfo, Evidence, EvidenceKind, Installation};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, AgentAdapter, Clock, OffsetLookup, Platform,
    PortResult, QuotaCapability, ReadOffset,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::agents::json::{object_of, stem, text_of, time_of, trim};
use crate::recipes::{JsonDocument, JsonSnapshotActivity, locate_executable};

use self::gemini::{accepts_chat_json, translate_gemini_chat_doc};
use self::generic_jsonl::{GenericJsonlActivity, extract_usage_quad};
use self::quotas::{DeepSeekQuota, GlmQuota, KimiQuota};
use self::vscode_tasks::{
    accepts_vscode_ui_messages, translate_vscode_task_doc, vscode_extension_task_roots,
};

async fn has_any_matching_file(
    platform: &Arc<dyn Platform>,
    root: &str,
    predicate: impl Fn(&str) -> bool,
) -> bool {
    let Ok(files) = platform.fs().list(root, true).await else {
        return false;
    };
    files.iter().any(|path| predicate(path))
}

// ============================= 1. Gemini CLI =============================

pub struct GeminiAdapter {
    info: AgentInfo,
}

impl Default for GeminiAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl GeminiAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("gemini", "Gemini CLI"),
        }
    }
}

#[async_trait]
impl AgentAdapter for GeminiAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let home = platform
            .environment()
            .get("GEMINI_CLI_HOME")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| paths.join(&[paths.home(), ".gemini"]));
        let tmp_dir = paths.join(&[&home, "tmp"]);
        let oauth_file = paths.join(&[&home, "oauth_creds.json"]);
        let has_chats = has_any_matching_file(platform, &tmp_dir, accepts_chat_json).await;
        let has_oauth = platform.fs().exists(&oauth_file).await;

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "gemini"]),
            "/opt/homebrew/bin/gemini".to_string(),
            "/usr/local/bin/gemini".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["gemini"], &refs).await;

        if executable.is_none() && !has_chats && !has_oauth {
            return Ok(None);
        }

        let data_directories = if platform.fs().exists(&tmp_dir).await {
            vec![tmp_dir.clone()]
        } else {
            Vec::new()
        };
        Ok(Some(Installation {
            executable,
            data_directories,
            version: None,
            details: BTreeMap::from([("tmpDir".to_string(), tmp_dir)]),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        let root = installation
            .data_directories
            .first()
            .cloned()
            .or_else(|| installation.details.get("tmpDir").cloned())?;
        Some(Arc::new(
            JsonSnapshotActivity::new(
                platform.clone(),
                vec![root],
                Arc::new(|doc| translate_gemini_chat_doc("gemini", doc)),
            )
            .with_accepts(Arc::new(accepts_chat_json)),
        ))
    }
}

// ============================= 2. Kimi CLI =============================

pub struct KimiAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl KimiAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("kimi", "Kimi CLI"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for KimiAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let home = platform
            .environment()
            .get("KIMI_HOME")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| paths.join(&[paths.home(), ".kimi"]));
        let sessions = paths.join(&[&home, "sessions"]);
        let config = paths.join(&[&home, "config.toml"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let config_exists = platform.fs().exists(&config).await;
        let has_env = ["KIMI_API_KEY", "MOONSHOT_API_KEY"].into_iter().any(|v| {
            platform
                .environment()
                .get(v)
                .is_some_and(|s| !s.trim().is_empty())
        });

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "kimi"]),
            "/opt/homebrew/bin/kimi".to_string(),
            "/usr/local/bin/kimi".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["kimi"], &refs).await;

        if executable.is_none() && !sessions_exists && !config_exists && !has_env {
            return Ok(None);
        }

        let mut details = BTreeMap::new();
        if config_exists {
            details.insert("configFile".to_string(), config);
        }
        let data_directories = if sessions_exists {
            vec![sessions]
        } else {
            Vec::new()
        };
        Ok(Some(Installation {
            executable,
            data_directories,
            version: None,
            details,
        }))
    }

    fn quota(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let config_file = installation.details.get("configFile").cloned();
        let has_env = ["KIMI_API_KEY", "MOONSHOT_API_KEY"].into_iter().any(|v| {
            platform
                .environment()
                .get(v)
                .is_some_and(|s| !s.trim().is_empty())
        });
        if config_file.is_none() && !has_env {
            return None;
        }
        Some(Arc::new(KimiQuota::new(
            platform.clone(),
            config_file,
            Arc::clone(&self.clock),
        )))
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "kimi",
        )))
    }
}

// ============================= 3. DeepSeek =============================

pub struct DeepSeekAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl DeepSeekAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("deepseek", "DeepSeek"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for DeepSeekAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let home = platform
            .environment()
            .get("DEEPSEEK_HOME")
            .filter(|v| !v.is_empty())
            .cloned()
            .unwrap_or_else(|| paths.join(&[paths.home(), ".deepseek"]));
        let sessions = paths.join(&[&home, "sessions"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let has_env = platform
            .environment()
            .get("DEEPSEEK_API_KEY")
            .is_some_and(|s| !s.trim().is_empty());

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "deepseek"]),
            "/opt/homebrew/bin/deepseek".to_string(),
            "/usr/local/bin/deepseek".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["deepseek"], &refs).await;

        if executable.is_none() && !sessions_exists && !has_env {
            return Ok(None);
        }

        Ok(Some(Installation {
            executable,
            data_directories: if sessions_exists {
                vec![sessions]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let has_env = platform
            .environment()
            .get("DEEPSEEK_API_KEY")
            .is_some_and(|s| !s.trim().is_empty());
        has_env.then(|| {
            Arc::new(DeepSeekQuota::new(
                platform.clone(),
                Arc::clone(&self.clock),
            )) as Arc<dyn QuotaCapability>
        })
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "deepseek",
        )))
    }
}

// ============================= 4. GLM / ZCode =============================

pub struct GlmAdapter {
    info: AgentInfo,
    clock: Arc<dyn Clock>,
}

impl GlmAdapter {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            info: AgentInfo::new("glm", "GLM / ZCode"),
            clock,
        }
    }
}

#[async_trait]
impl AgentAdapter for GlmAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    fn supports_quota(&self) -> bool {
        true
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let sessions = paths.join(&[paths.home(), ".glm", "sessions"]);
        let zcode_db = paths.join(&[paths.home(), ".zcode", "cli", "db", "db.sqlite"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let zcode_exists = platform.fs().exists(&zcode_db).await;
        let has_env = ["GLM_API_KEY", "ZHIPU_API_KEY"].into_iter().any(|v| {
            platform
                .environment()
                .get(v)
                .is_some_and(|s| !s.trim().is_empty())
        });

        if !sessions_exists && !zcode_exists && !has_env {
            return Ok(None);
        }

        Ok(Some(Installation {
            executable: None,
            data_directories: if sessions_exists {
                vec![sessions]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        let has_env = ["GLM_API_KEY", "ZHIPU_API_KEY"].into_iter().any(|v| {
            platform
                .environment()
                .get(v)
                .is_some_and(|s| !s.trim().is_empty())
        });
        has_env.then(|| {
            Arc::new(GlmQuota::new(platform.clone(), Arc::clone(&self.clock)))
                as Arc<dyn QuotaCapability>
        })
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "glm",
        )))
    }
}

// ============================= 5 & 6. Cline / Roo Code =============================

pub struct VsCodeExtensionAdapter {
    info: AgentInfo,
    extension_id: &'static str,
    default_model: &'static str,
}

impl VsCodeExtensionAdapter {
    pub fn cline() -> Self {
        Self {
            info: AgentInfo::new("cline", "Cline"),
            extension_id: "saoudrizwan.claude-dev",
            default_model: "cline",
        }
    }

    pub fn roo() -> Self {
        Self {
            info: AgentInfo::new("roo", "Roo Code"),
            extension_id: "rooveterinaryinc.roo-cline",
            default_model: "roo",
        }
    }
}

#[async_trait]
impl AgentAdapter for VsCodeExtensionAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let mut existing = Vec::new();
        for root in vscode_extension_task_roots(platform, self.extension_id) {
            if platform.fs().exists(&root).await {
                existing.push(root);
            }
        }
        if existing.is_empty() {
            return Ok(None);
        }
        Ok(Some(Installation {
            executable: None,
            data_directories: existing,
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        let default_model = self.default_model;
        Some(Arc::new(
            JsonSnapshotActivity::new(
                platform.clone(),
                installation.data_directories.clone(),
                Arc::new(move |doc| translate_vscode_task_doc(default_model, doc)),
            )
            .with_accepts(Arc::new(accepts_vscode_ui_messages)),
        ))
    }
}

// ============================= 7. Goose =============================

pub struct GooseAdapter {
    info: AgentInfo,
}

impl Default for GooseAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl GooseAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("goose", "Goose"),
        }
    }
}

struct GooseActivity {
    platform: Arc<dyn Platform>,
    watched: Vec<String>,
    db_path: Option<String>,
    jsonl: GenericJsonlActivity,
}

impl GooseActivity {
    async fn collect_db(
        &self,
        db_path: &str,
        offset_of: OffsetLookup<'_>,
    ) -> Option<ActivityBatch> {
        let stat = self.platform.fs().stat(db_path).await?;
        let stored = offset_of(db_path);
        if let Some(ref prev) = stored
            && prev.size == Some(stat.size)
            && prev.modified == Some(stat.modified)
        {
            return None;
        }
        let path_owned = db_path.to_string();
        let fallback_at = stat.modified;
        let evidence = tokio::task::spawn_blocking(move || read_goose_db(&path_owned, fallback_at))
            .await
            .ok()??;
        let mut offsets = BTreeMap::new();
        offsets.insert(
            db_path.to_string(),
            ReadOffset {
                bytes: stat.size,
                size: Some(stat.size),
                modified: Some(stat.modified),
                identity: stat.identity,
                state: None,
            },
        );
        let reset_sources = if stored.is_some() {
            vec![db_path.to_string()]
        } else {
            Vec::new()
        };
        Some(ActivityBatch {
            evidence,
            offsets,
            reset_sources,
        })
    }
}

fn read_goose_db(db_path: &str, fallback_at: DateTime<Utc>) -> Option<Vec<Evidence>> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    let mut stmt = conn
        .prepare(
            "SELECT id, model_config_json, accumulated_input_tokens, accumulated_output_tokens, updated_at
             FROM sessions
             WHERE COALESCE(accumulated_input_tokens, 0) + COALESCE(accumulated_output_tokens, 0) > 0",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .ok()?;
    let mut out = Vec::new();
    for row in rows.flatten() {
        let (session_id, model_cfg, inp, outp, updated) = row;
        let input = inp.unwrap_or(0).max(0) as u64;
        let output = outp.unwrap_or(0).max(0) as u64;
        if input + output == 0 {
            continue;
        }
        let model = model_cfg
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .and_then(|v| text_of(v.get("model_name")).or_else(|| text_of(v.get("model"))))
            .unwrap_or_else(|| "goose".to_string());
        let at = updated
            .as_deref()
            .and_then(|s| quotanest_protocol::datetime::parse(s).ok())
            .unwrap_or(fallback_at);
        out.push(Evidence {
            session_id: session_id.clone(),
            at,
            is_sidechain: false,
            kind: EvidenceKind::TokensUsed {
                source: db_path.to_string(),
                key: format!("s:{session_id}"),
                model,
                input,
                output,
                cache_read: 0,
                cache_write: 0,
            },
        });
    }
    Some(out)
}

#[async_trait]
impl ActivityCapability for GooseActivity {
    fn watched_directories(&self) -> &[String] {
        &self.watched
    }

    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        let mut combined = self.jsonl.collect(now, offset_of).await?;
        if let Some(ref db) = self.db_path
            && let Some(batch) = self.collect_db(db, offset_of).await
        {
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
        if let Some(ref db) = self.db_path
            && let Some(batch) = self.collect_db(db, offset_of).await
            && !emit(batch)
        {
            return Ok(());
        }
        self.jsonl.collect_stream(now, offset_of, emit).await
    }
}

#[async_trait]
impl AgentAdapter for GooseAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let sessions = paths.join(&[paths.home(), ".local", "share", "goose", "sessions"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let db = paths.join(&[&sessions, "sessions.db"]);
        let db_exists = platform.fs().exists(&db).await;

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "goose"]),
            "/opt/homebrew/bin/goose".to_string(),
            "/usr/local/bin/goose".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["goose"], &refs).await;

        if executable.is_none() && !sessions_exists {
            return Ok(None);
        }

        let mut details = BTreeMap::new();
        if db_exists {
            details.insert("dbPath".to_string(), db);
        }
        Ok(Some(Installation {
            executable,
            data_directories: if sessions_exists {
                vec![sessions]
            } else {
                Vec::new()
            },
            version: None,
            details,
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GooseActivity {
            platform: platform.clone(),
            watched: installation.data_directories.clone(),
            db_path: installation.details.get("dbPath").cloned(),
            jsonl: GenericJsonlActivity::new(
                platform.clone(),
                installation.data_directories.clone(),
                "goose",
            ),
        }))
    }
}

// ============================= 8. Kiro =============================

pub struct KiroAdapter {
    info: AgentInfo,
}

impl Default for KiroAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl KiroAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("kiro", "Kiro"),
        }
    }
}

#[async_trait]
impl AgentAdapter for KiroAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let sessions = paths.join(&[paths.home(), ".kiro", "sessions"]);
        let cli_db = paths.join(&[paths.home(), ".local", "share", "kiro-cli", "data.sqlite3"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let cli_db_exists = platform.fs().exists(&cli_db).await;

        let mut app_exists = false;
        for app_dir in paths.application_directories() {
            if platform
                .fs()
                .exists(&paths.join(&[app_dir, "Kiro.app"]))
                .await
            {
                app_exists = true;
                break;
            }
        }

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "kiro-cli"]),
            paths.join(&[paths.home(), ".local", "bin", "kiro"]),
            "/opt/homebrew/bin/kiro-cli".to_string(),
            "/opt/homebrew/bin/kiro".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["kiro-cli", "kiro"], &refs).await;

        // 忽略仅含 `~/.kiro/skills` 或 `settings/mcp.json` 的空配置目录。
        if executable.is_none() && !app_exists && !sessions_exists && !cli_db_exists {
            return Ok(None);
        }

        Ok(Some(Installation {
            executable,
            data_directories: if sessions_exists {
                vec![sessions]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "kiro",
        )))
    }
}

// ============================= 9. Amp =============================

pub struct AmpAdapter {
    info: AgentInfo,
}

impl Default for AmpAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl AmpAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("amp", "Amp"),
        }
    }
}

fn translate_amp_thread(doc: &JsonDocument) -> Vec<Evidence> {
    let Some(root) = doc.json.as_object() else {
        return Vec::new();
    };
    let session_id = text_of(root.get("id")).unwrap_or_else(|| stem(&doc.path));
    let Some(messages) = root.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut evidence = Vec::new();
    for (idx, item) in messages.iter().enumerate() {
        let Some(msg) = item.as_object() else {
            continue;
        };
        let Some((input, output, cache_read, cache_write)) = extract_usage_quad(msg) else {
            continue;
        };
        let at = time_of(msg.get("timestamp"))
            .or_else(|| time_of(msg.get("createdAt")))
            .unwrap_or(doc.modified);
        let model = text_of(msg.get("model"))
            .or_else(|| object_of(msg.get("usage")).and_then(|u| text_of(u.get("model"))))
            .map(|m| trim(&m).to_string())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| "amp".to_string());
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
                input,
                output,
                cache_read,
                cache_write,
            },
        });
    }
    evidence
}

#[async_trait]
impl AgentAdapter for AmpAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let threads = paths.join(&[paths.home(), ".local", "share", "amp", "threads"]);
        let threads_exists = platform.fs().exists(&threads).await;
        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "amp"]),
            "/opt/homebrew/bin/amp".to_string(),
            "/usr/local/bin/amp".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["amp"], &refs).await;
        if executable.is_none() && !threads_exists {
            return Ok(None);
        }
        Ok(Some(Installation {
            executable,
            data_directories: if threads_exists {
                vec![threads]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(JsonSnapshotActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            Arc::new(translate_amp_thread),
        )))
    }
}

// ============================= 10. Factory Droid =============================

pub struct DroidAdapter {
    info: AgentInfo,
}

impl Default for DroidAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl DroidAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("droid", "Factory Droid"),
        }
    }
}

#[async_trait]
impl AgentAdapter for DroidAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let sessions = paths.join(&[paths.home(), ".factory", "sessions"]);
        let sessions_exists = platform.fs().exists(&sessions).await;
        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "droid"]),
            "/opt/homebrew/bin/droid".to_string(),
            "/usr/local/bin/droid".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["droid"], &refs).await;
        if executable.is_none() && !sessions_exists {
            return Ok(None);
        }
        Ok(Some(Installation {
            executable,
            data_directories: if sessions_exists {
                vec![sessions]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "droid",
        )))
    }
}

// ============================= 11. Qwen Code =============================

pub struct QwenAdapter {
    info: AgentInfo,
}

impl Default for QwenAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl QwenAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("qwen", "Qwen Code"),
        }
    }
}

#[async_trait]
impl AgentAdapter for QwenAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let tmp_dir = paths.join(&[paths.home(), ".qwen", "tmp"]);
        let sessions_dir = paths.join(&[paths.home(), ".qwen", "sessions"]);
        let has_chats = has_any_matching_file(platform, &tmp_dir, accepts_chat_json).await;
        let sessions_exists = platform.fs().exists(&sessions_dir).await;

        let explicit = [
            paths.join(&[paths.home(), ".local", "bin", "qwen"]),
            "/opt/homebrew/bin/qwen".to_string(),
            "/usr/local/bin/qwen".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["qwen"], &refs).await;

        if executable.is_none() && !has_chats && !sessions_exists {
            return Ok(None);
        }

        let mut dirs = Vec::new();
        let mut details = BTreeMap::new();
        if has_chats || platform.fs().exists(&tmp_dir).await {
            dirs.push(tmp_dir.clone());
            details.insert("tmpDir".to_string(), tmp_dir);
        }
        if sessions_exists {
            dirs.push(sessions_dir.clone());
            details.insert("sessionsDir".to_string(), sessions_dir);
        }

        Ok(Some(Installation {
            executable,
            data_directories: dirs,
            version: None,
            details,
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if let Some(tmp_dir) = installation.details.get("tmpDir") {
            return Some(Arc::new(
                JsonSnapshotActivity::new(
                    platform.clone(),
                    vec![tmp_dir.clone()],
                    Arc::new(|doc| translate_gemini_chat_doc("qwen", doc)),
                )
                .with_accepts(Arc::new(accepts_chat_json)),
            ));
        }
        if let Some(sessions_dir) = installation.details.get("sessionsDir") {
            return Some(Arc::new(GenericJsonlActivity::new(
                platform.clone(),
                vec![sessions_dir.clone()],
                "qwen",
            )));
        }
        None
    }
}

// ============================= 12. Windsurf =============================

pub struct WindsurfAdapter {
    info: AgentInfo,
}

impl Default for WindsurfAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl WindsurfAdapter {
    pub fn new() -> Self {
        Self {
            info: AgentInfo::new("windsurf", "Windsurf"),
        }
    }
}

#[async_trait]
impl AgentAdapter for WindsurfAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        let paths = platform.paths();
        let cascade = paths.join(&[paths.home(), ".codeium", "windsurf", "cascade"]);
        let cascade_exists = platform.fs().exists(&cascade).await;

        let mut app_exists = false;
        for app_dir in paths.application_directories() {
            if platform
                .fs()
                .exists(&paths.join(&[app_dir, "Windsurf.app"]))
                .await
            {
                app_exists = true;
                break;
            }
        }

        let explicit = [
            "/Applications/Windsurf.app/Contents/Resources/app/bin/windsurf".to_string(),
            "/opt/homebrew/bin/windsurf".to_string(),
            "/usr/local/bin/windsurf".to_string(),
        ];
        let refs: Vec<&str> = explicit.iter().map(String::as_str).collect();
        let executable = locate_executable(platform.as_ref(), &["windsurf"], &refs).await;

        if executable.is_none() && !app_exists && !cascade_exists {
            return Ok(None);
        }

        Ok(Some(Installation {
            executable,
            data_directories: if cascade_exists {
                vec![cascade]
            } else {
                Vec::new()
            },
            version: None,
            details: BTreeMap::new(),
        }))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        None
    }

    fn activity(
        &self,
        installation: &Installation,
        platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        if installation.data_directories.is_empty() {
            return None;
        }
        Some(Arc::new(GenericJsonlActivity::new(
            platform.clone(),
            installation.data_directories.clone(),
            "windsurf",
        )))
    }
}
