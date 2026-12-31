//! 本机已启用 Skill 盘点：按来源优先级去重保留首次归类。
use crate::paths::ScanRoots;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

pub const GROUP_LOCAL: &str = "local";
pub const GROUP_GEMINI_PLUGIN: &str = "gemini-plugin";
pub const GROUP_BOT: &str = "bot";

pub const GROUP_DEFS: &[(&str, &str)] = &[
    (GROUP_LOCAL, "本地 Skills (~/.agents)"),
    (GROUP_GEMINI_PLUGIN, "Gemini 插件"),
    (GROUP_BOT, "Bot 专属"),
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillEntry {
    pub name: String,
    pub group_id: String,
    pub group: String,
    pub source_detail: Option<String>,
}

/// 按固定优先级盘点三类目录中已启用的 Skill，重名保留首次命中归类。
pub fn scan_enabled_skills(roots: &ScanRoots) -> Vec<SkillEntry> {
    let mut seen = BTreeSet::new();
    let mut skills = Vec::new();

    // 1. ~/.agents/skills/*/SKILL.md：本地 Skills (~/.agents)
    for name in sorted_skill_dirs(&roots.agents_skills_dir) {
        if roots
            .agents_skills_dir
            .join(&name)
            .join("SKILL.md")
            .is_file()
            && seen.insert(name.clone())
        {
            let (group_id, group) = (GROUP_LOCAL, "本地 Skills (~/.agents)");
            skills.push(SkillEntry {
                name,
                group_id: group_id.into(),
                group: group.into(),
                source_detail: None,
            });
        }
    }

    // 2. ~/.gemini/config/plugins/*/skills/*/SKILL.md：跳过 config.json 中 enabled == false 的插件
    let disabled_plugins =
        load_disabled_gemini_plugins(&roots.gemini_config_dir.join("config.json"));
    let plugins_dir = roots.gemini_config_dir.join("plugins");
    for plugin_name in sorted_skill_dirs(&plugins_dir) {
        if disabled_plugins.contains(&plugin_name) {
            continue;
        }
        let plugin_skills_dir = plugins_dir.join(&plugin_name).join("skills");
        for skill_name in sorted_skill_dirs(&plugin_skills_dir) {
            if plugin_skills_dir
                .join(&skill_name)
                .join("SKILL.md")
                .is_file()
                && seen.insert(skill_name.clone())
            {
                skills.push(SkillEntry {
                    name: skill_name,
                    group_id: GROUP_GEMINI_PLUGIN.into(),
                    group: "Gemini 插件".into(),
                    source_detail: Some(plugin_name.clone()),
                });
            }
        }
    }

    // 3. ~/.orca/bots/*/skills/*/SKILL.md：归类为 Bot 专属
    for bot_name in sorted_skill_dirs(&roots.orca_bots_dir) {
        let bot_skills_dir = roots.orca_bots_dir.join(&bot_name).join("skills");
        for skill_name in sorted_skill_dirs(&bot_skills_dir) {
            if bot_skills_dir.join(&skill_name).join("SKILL.md").is_file()
                && seen.insert(skill_name.clone())
            {
                skills.push(SkillEntry {
                    name: skill_name,
                    group_id: GROUP_BOT.into(),
                    group: "Bot 专属".into(),
                    source_detail: Some(bot_name.clone()),
                });
            }
        }
    }

    skills
}

/// 读取 `~/.gemini/config/config.json`，提取显式标记 `enabled == false` 的插件集合。
fn load_disabled_gemini_plugins(config_path: &Path) -> BTreeSet<String> {
    let mut disabled = BTreeSet::new();
    let Ok(bytes) = fs::read(config_path) else {
        return disabled;
    };
    let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
        return disabled;
    };
    let Some(plugins) = json.get("plugins").and_then(Value::as_object) else {
        return disabled;
    };
    for (name, value) in plugins {
        let is_disabled = match value {
            Value::Bool(false) => true,
            Value::Object(obj) => obj.get("enabled").and_then(Value::as_bool) == Some(false),
            _ => false,
        };
        if is_disabled {
            disabled.insert(name.clone());
        }
    }
    disabled
}

/// 返回目录下所有合法子目录名（按字典序排序，跳过 `.` 开头和 `.disabled` 结尾）。
fn sorted_skill_dirs(root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names = BTreeMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        // 使用 path.is_dir() 以支持软链接指向的 Skill 目录。
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') || name.ends_with(".disabled") {
            continue;
        }
        names.insert(name, ());
    }
    names.into_keys().collect()
}
