//! ZYGlance 插件合同，与 Tauri 和任何业务功能无关。
pub mod package;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const API_VERSION: &str = "1.8.0";
pub const MAX_PACKAGE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Contribution {
    pub id: String,
    pub slot: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: String,
    pub data_version: u32,
    pub platforms: Vec<String>,
    pub ui: String,
    pub css: Option<String>,
    pub backend: Option<String>,
    pub permissions: Vec<String>,
    pub dependencies: BTreeMap<String, String>,
    pub contributions: Vec<Contribution>,
    pub files: BTreeMap<String, String>,
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 200
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_. /".contains(&b))
}

pub fn satisfies(version: &str, range: &str) -> bool {
    semver::Version::parse(version)
        .ok()
        .zip(semver::VersionReq::parse(range).ok())
        .is_some_and(|(version, range)| range.matches(&version))
}
pub fn upgrade_allowed(previous: &Manifest, next: &Manifest) -> bool {
    previous.data_version == next.data_version
        && semver::Version::parse(&next.version).ok()
            >= semver::Version::parse(&previous.version).ok()
}

/// 随附包只接受 SemVer 优先级更高的版本，构建元数据不触发更新。
pub fn is_newer_version(previous: &str, next: &str) -> bool {
    semver::Version::parse(next)
        .ok()
        .zip(semver::Version::parse(previous).ok())
        .is_some_and(|(next, previous)| next.cmp_precedence(&previous).is_gt())
}

impl Manifest {
    pub fn validate(&self, platform: &str) -> Result<(), String> {
        if !valid_id(&self.id) || self.name.is_empty() || self.name.len() > 100 {
            return Err("插件名称或 ID 无效".into());
        }
        semver::Version::parse(&self.version).map_err(|_| "插件版本无效")?;
        let requirement =
            semver::VersionReq::parse(&self.api_version).map_err(|_| "平台接口版本无效")?;
        if !requirement.matches(&semver::Version::parse(API_VERSION).unwrap()) {
            return Err("插件需要不同的平台接口版本".into());
        }
        if self.data_version == 0 || !self.platforms.iter().any(|p| p == platform) {
            return Err("插件数据版本或运行平台不兼容".into());
        }
        if self.permissions.iter().any(|p| !valid_permission(p)) {
            return Err("插件请求了平台尚未支持的权限".into());
        }
        if self.backend.is_some() && !self.permissions.iter().any(|p| p == "background") {
            return Err("后台插件必须声明 background 权限".into());
        }
        for path in std::iter::once(&self.ui)
            .chain(self.css.iter())
            .chain(self.backend.iter())
        {
            if !valid_path(path) || !self.files.contains_key(path) {
                return Err("插件入口不在校验文件清单中".into());
            }
        }
        for (path, hash) in &self.files {
            if !valid_path(path)
                || path == "plugin.json"
                || hash.len() != 64
                || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("插件文件校验清单无效".into());
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for c in &self.contributions {
            if !valid_id(&c.id)
                || !ids.insert(&c.id)
                || c.title.is_empty()
                || !matches!(
                    c.slot.as_str(),
                    "popover" | "dashboard" | "settings" | "menubar"
                )
                || c.page.as_ref().is_some_and(|p| !valid_id(p))
                || c.visibility
                    .as_ref()
                    .is_some_and(|v| !matches!(v.as_str(), "calendar" | "pomodoro"))
                || (c.slot == "menubar"
                    && !c.metric.as_ref().is_some_and(|m| {
                        metric_permission(m).is_some_and(|permission| {
                            self.permissions.iter().any(|p| p == permission)
                        })
                    }))
                || (c.slot != "menubar" && c.metric.is_some())
            {
                return Err("插件展示入口无效或重复".into());
            }
        }
        for (id, range) in &self.dependencies {
            if !valid_id(id) || id == &self.id || semver::VersionReq::parse(range).is_err() {
                return Err("插件依赖声明无效".into());
            }
        }
        Ok(())
    }
}

pub fn valid_permission(permission: &str) -> bool {
    matches!(
        permission,
        "storage"
            | "background"
            | "preferences.read"
            | "calendar.read"
            | "calendar.settings"
            | "usage.read"
            | "usage.settings"
            | "usage.export"
            | "system.read"
            | "system.settings"
            | "notch.read"
            | "notch.control"
            | "notifications.read"
            | "notifications.send"
    )
}

pub fn metric_permission(metric: &str) -> Option<&'static str> {
    match metric {
        "codex" | "claude" | "todayTokens" | "claudeFable" | "antigravity" => Some("usage.read"),
        "cpu" | "gpu" | "ram" | "disk" | "upload" | "download" => Some("system.read"),
        _ => None,
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub name: String,
    pub payload: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub result: Option<Value>,
    pub error: Option<String>,
    #[serde(default)]
    pub events: Vec<Event>,
}

pub fn response(id: u64, result: Result<Value, String>, events: Vec<Event>) -> Response {
    match result {
        Ok(value) => Response {
            id,
            result: Some(value),
            error: None,
            events,
        },
        Err(error) => Response {
            id,
            result: None,
            error: Some(error),
            events,
        },
    }
}
