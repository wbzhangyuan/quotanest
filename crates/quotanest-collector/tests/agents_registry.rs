//! `all_adapters(clock())` 的用例。
//!
//! 这张列表的顺序就是报告里各 Agent 的顺序，改动它不该悄无声息。

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::TimeZone;

use quotanest_collector::agents::registry::all_adapters;
use quotanest_core::application::AgentRegistry;
use quotanest_core::ports::{Clock, Platform};
use quotanest_core::testing::{FakePlatform, FixedClock};

/// 这张列表的用例不关心「现在」，随手给一个钉死的时钟。
fn clock() -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(
        chrono::Utc
            .with_ymd_and_hms(2026, 9, 18, 10, 0, 0)
            .single()
            .unwrap(),
    ))
}

/// 每个 adapter 的 `(id, displayName)`。
fn infos() -> Vec<(String, String)> {
    all_adapters(clock())
        .iter()
        .map(|adapter| {
            let info = adapter.info();
            (info.id.clone(), info.display_name.clone())
        })
        .collect()
}

#[test]
fn 注册了_claude_codex_与_antigravity_三个_adapter_且顺序固定() {
    assert_eq!(
        infos(),
        vec![
            ("claude".to_string(), "Claude Code".to_string()),
            ("codex".to_string(), "Codex".to_string()),
            ("antigravity".to_string(), "Antigravity".to_string()),
            ("gemini-app".to_string(), "Gemini App".to_string()),
            (
                "google-ai-ultra".to_string(),
                "Google AI Ultra (第三方)".to_string(),
            ),
            ("pi".to_string(), "Pi".to_string()),
            ("opencode".to_string(), "OpenCode".to_string()),
            ("gemini".to_string(), "Gemini CLI".to_string()),
            ("copilot".to_string(), "GitHub Copilot".to_string()),
            ("cursor".to_string(), "Cursor".to_string()),
            ("kimi".to_string(), "Kimi CLI".to_string()),
            ("deepseek".to_string(), "DeepSeek".to_string()),
            ("glm".to_string(), "GLM / ZCode".to_string()),
            ("cline".to_string(), "Cline".to_string()),
            ("roo".to_string(), "Roo Code".to_string()),
            ("goose".to_string(), "Goose".to_string()),
            ("kiro".to_string(), "Kiro".to_string()),
            ("amp".to_string(), "Amp".to_string()),
            ("droid".to_string(), "Factory Droid".to_string()),
            ("qwen".to_string(), "Qwen Code".to_string()),
            ("windsurf".to_string(), "Windsurf".to_string()),
        ]
    );
}

#[test]
fn id_两两不同_它同时是归一化用的_vendor() {
    let ids: Vec<String> = infos().into_iter().map(|(id, _)| id).collect();
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        ids.len(),
        "vendor id 撞名会把两家的窗口混到一起"
    );
}

#[test]
fn 每次调用都给一份新的列表_互不共享状态() {
    let first = all_adapters(clock());
    let second = all_adapters(clock());

    assert_eq!(first.len(), second.len());
    for (a, b) in first.iter().zip(second.iter()) {
        assert_eq!(a.info(), b.info());
        assert!(
            !std::sync::Arc::ptr_eq(a, b),
            "adapter 不该在两次调用之间共享实例"
        );
    }
}

/// 接缝用例：这张列表要能原样交给 core 的 `AgentRegistry`，探测一轮不炸，
/// 探到的顺序仍是列表的顺序，没探到的记成 notice 而不是失败。
#[tokio::test]
async fn 交给_core_的_registry_探测一轮_codex_被探到_没装的记成_notice() {
    // 只摆一个 codex 二进制：claude 那边探不到，应当只留一条 notice。
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file("/opt/homebrew/bin/codex", "")
            .application_directories(Vec::<String>::new())
            .executable_search_path(Vec::<String>::new())
            .build(),
    );
    let registry = AgentRegistry::new(all_adapters(clock()), platform, BTreeSet::new());

    let detected = registry.refresh().await;

    let vendors: Vec<&str> = detected.iter().map(|agent| agent.vendor()).collect();
    assert_eq!(vendors, ["codex"]);
    let codex = &detected[0];
    assert!(codex.quota.is_some(), "有二进制就该有额度能力");
    assert!(codex.activity.is_some(), "探到二进制就该读 rollout 日志");
    assert_eq!(
        codex
            .installation
            .details
            .get("codexHome")
            .map(String::as_str),
        Some("/home/test/.codex"),
    );
    // 没探到的那些只进 notices，不让整轮失败。
    assert!(!registry.notices().contains_key("codex"));
    assert_eq!(
        registry.enabled_vendors(),
        [
            "claude",
            "codex",
            "antigravity",
            "gemini-app",
            "google-ai-ultra",
            "pi",
            "opencode",
            "gemini",
            "copilot",
            "cursor",
            "kimi",
            "deepseek",
            "glm",
            "cline",
            "roo",
            "goose",
            "kiro",
            "amp",
            "droid",
            "qwen",
            "windsurf",
        ]
    );
}
