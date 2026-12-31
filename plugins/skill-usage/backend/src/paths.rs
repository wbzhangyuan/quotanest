//! 跨平台 Skill 与对话日志扫描根目录解析，支持测试注入自定义根路径。
use crate::parser::Engine;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

const MAX_WALK_DEPTH: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PathEntry {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub path: String,
    pub exists: bool,
}

#[derive(Debug, Clone)]
pub struct LogFile {
    pub path: PathBuf,
    pub engine: Engine,
}

#[derive(Debug, Clone)]
pub struct ScanRoots {
    pub agents_skills_dir: PathBuf,
    pub gemini_config_dir: PathBuf,
    pub orca_bots_dir: PathBuf,
    pub orca_agy_sessions_dir: PathBuf,
    pub standalone_agy_brain_dir: PathBuf,
    pub codex_sessions_dir: PathBuf,
    pub claude_projects_dir: PathBuf,
}

impl ScanRoots {
    /// 基于当前系统用户主目录构建默认扫描根路径。
    pub fn from_system() -> Self {
        let home = user_home_dir().unwrap_or_else(|| PathBuf::from("."));
        let mut roots = Self::from_home(&home);
        roots.orca_agy_sessions_dir = system_orca_agy_sessions_dir(&home);
        roots
    }

    /// 以指定目录作为主目录构建扫描根路径（供测试与隔离夹具使用）。
    pub fn from_home(home: &Path) -> Self {
        Self {
            agents_skills_dir: home.join(".agents").join("skills"),
            gemini_config_dir: home.join(".gemini").join("config"),
            orca_bots_dir: home.join(".orca").join("bots"),
            orca_agy_sessions_dir: default_orca_agy_sessions_dir(home),
            standalone_agy_brain_dir: home.join(".gemini").join("antigravity").join("brain"),
            codex_sessions_dir: home.join(".codex").join("sessions"),
            claude_projects_dir: home.join(".claude").join("projects"),
        }
    }

    /// 返回当前检测到的 Skill 根目录与日志目录状态，供设置页只读展示。
    pub fn path_statuses(&self) -> Vec<PathEntry> {
        vec![
            entry(
                "agents-skills",
                "本地 Skill (~/.agents/skills)",
                "skills",
                &self.agents_skills_dir,
            ),
            entry(
                "gemini-plugins",
                "Gemini 插件 Skill (~/.gemini/config/plugins)",
                "skills",
                &self.gemini_config_dir.join("plugins"),
            ),
            entry(
                "orca-bots",
                "Orca Bot Skill (~/.orca/bots)",
                "skills",
                &self.orca_bots_dir,
            ),
            entry(
                "orca-agy-logs",
                "Orca 托管 AGY 对话日志",
                "logs",
                &self.orca_agy_sessions_dir,
            ),
            entry(
                "standalone-agy-logs",
                "独立 AGY 对话日志",
                "logs",
                &self.standalone_agy_brain_dir,
            ),
            entry(
                "codex-logs",
                "Codex 对话日志 (~/.codex/sessions)",
                "logs",
                &self.codex_sessions_dir,
            ),
            entry(
                "claude-logs",
                "Claude Code 对话日志 (~/.claude/projects)",
                "logs",
                &self.claude_projects_dir,
            ),
        ]
    }

    /// 枚举四类日志源下的全部 JSONL 对话文件。
    pub fn collect_log_files(&self) -> Vec<LogFile> {
        let mut seen = BTreeSet::new();
        let mut files = Vec::new();
        let mut push = |path: PathBuf, engine: Engine| {
            let key = path.to_string_lossy().to_string();
            if seen.insert(key) {
                files.push(LogFile { path, engine });
            }
        };

        // 1. Orca 托管 AGY：<orca_agy_sessions_dir>/*/brain/*/.system_generated/logs/transcript.jsonl
        if let Ok(sessions) = fs::read_dir(&self.orca_agy_sessions_dir) {
            for session in sessions.flatten() {
                let brain_dir = session.path().join("brain");
                if let Ok(convs) = fs::read_dir(&brain_dir) {
                    for conv in convs.flatten() {
                        let transcript = conv
                            .path()
                            .join(".system_generated")
                            .join("logs")
                            .join("transcript.jsonl");
                        if transcript.is_file() {
                            push(transcript, Engine::Agy);
                        }
                    }
                }
            }
        }

        // 2. 独立 AGY：<standalone_agy_brain_dir>/*/.system_generated/logs/transcript.jsonl
        if let Ok(convs) = fs::read_dir(&self.standalone_agy_brain_dir) {
            for conv in convs.flatten() {
                let transcript = conv
                    .path()
                    .join(".system_generated")
                    .join("logs")
                    .join("transcript.jsonl");
                if transcript.is_file() {
                    push(transcript, Engine::Agy);
                }
            }
        }

        // 3. Codex：<codex_sessions_dir>/**/*.jsonl
        walk_jsonl(&self.codex_sessions_dir, 0, &mut |path| {
            push(path, Engine::Codex);
        });

        // 4. Claude Code：<claude_projects_dir>/**/*.jsonl
        walk_jsonl(&self.claude_projects_dir, 0, &mut |path| {
            push(path, Engine::Claude);
        });

        files
    }
}

fn entry(id: &str, label: &str, kind: &str, path: &Path) -> PathEntry {
    PathEntry {
        id: id.into(),
        label: label.into(),
        kind: kind.into(),
        path: path.to_string_lossy().to_string(),
        exists: path.exists(),
    }
}

fn user_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(profile));
    }
    match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
        (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
            let mut full = drive;
            full.push(path);
            Some(PathBuf::from(full))
        }
        _ => None,
    }
}

fn default_orca_agy_sessions_dir(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home.join("Library")
            .join("Application Support")
            .join("orca")
            .join("agy-sessions")
    }
    #[cfg(target_os = "windows")]
    {
        home.join("AppData")
            .join("Roaming")
            .join("orca")
            .join("agy-sessions")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        home.join(".config").join("orca").join("agy-sessions")
    }
}

fn system_orca_agy_sessions_dir(home: &Path) -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        default_orca_agy_sessions_dir(home)
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(appdata).join("orca").join("agy-sessions");
        }
        default_orca_agy_sessions_dir(home)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("orca").join("agy-sessions");
        }
        default_orca_agy_sessions_dir(home)
    }
}

fn walk_jsonl(dir: &Path, depth: usize, out: &mut impl FnMut(PathBuf)) {
    if depth > MAX_WALK_DEPTH || !dir.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_jsonl(&path, depth + 1, out);
        } else if file_type.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
        {
            out(path);
        }
    }
}
