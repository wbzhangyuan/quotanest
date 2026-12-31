//! `ClaudeAdapter::detect` 与三项能力的用例，全部用 `FakePlatform` 摆文件系统。
//!
//! `quota()` 返回 `Arc<dyn QuotaCapability>`，向下转型要给端口加 `Any`、代价不值，
//! 所以不去读能力对象的字段，改从接缝的另一端验：真跑一次 `read()`，
//! 看**引擎进程**收到的工作目录、环境、参数，以及读出来的 `accountId` 是不是来自
//! `details[profile]` 指的那个档案。这条断言盖住
//! adapter → ClaudeQuota → EngineQuota → Platform 一整条链路。

use std::sync::Arc;

use chrono::{TimeZone, Utc};

use quotanest_collector::agents::claude::adapter::{
    CLAUDE_CONFIG_DIR_ENV, CLAUDE_CONFIG_DIR_KEY, CLAUDE_PROFILE_KEY, CLAUDE_PROJECTS_EXISTS_KEY,
    CLAUDE_PROJECTS_KEY, ClaudeAdapter,
};
use quotanest_collector::agents::claude::quota::{
    CLAUDE_USAGE_REQUEST_ID, CLAUDE_USAGE_REQUEST_LINE, claude_engine_environment,
    claude_usage_arguments,
};
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{AgentAdapter, Platform, QuotaCapability};
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use serde_json::json;

const HOME: &str = "/home/test";
const DEFAULT_CONFIG_DIR: &str = "/home/test/.claude";
const DEFAULT_PROJECTS: &str = "/home/test/.claude/projects";
const VERSIONS_DIR: &str = "/home/test/.local/share/claude/versions";
const LOCAL_BIN: &str = "/home/test/.local/bin/claude";

fn adapter() -> ClaudeAdapter {
    // 本文件只测 detect 与三项能力在不在，不断言任何时间字段；时钟钉死即可。
    ClaudeAdapter::new(Arc::new(FixedClock::new(
        Utc.with_ymd_and_hms(2026, 9, 18, 10, 0, 0)
            .single()
            .unwrap(),
    )))
}

/// `detect` 的返回值，断言里当作「装上了」。
async fn detect(platform: &Arc<dyn Platform>) -> Installation {
    adapter()
        .detect(platform)
        .await
        .expect("这个实现从不失败")
        .expect("这台机器上装了 Claude Code")
}

fn detail<'a>(installation: &'a Installation, key: &str) -> Option<&'a str> {
    installation.details.get(key).map(String::as_str)
}

#[tokio::test]
async fn info_就是归一化用的_vendor_与展示名() {
    assert_eq!(adapter().info(), &AgentInfo::new("claude", "Claude Code"));
}

#[tokio::test]
async fn 默认配置目录与档案路径_details_四个键齐全() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file(LOCAL_BIN, "")
            .directory(DEFAULT_PROJECTS)
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(installation.executable.as_deref(), Some(LOCAL_BIN));
    assert_eq!(
        installation.data_directories,
        [DEFAULT_PROJECTS.to_string()]
    );
    assert_eq!(
        installation.version, None,
        "不是版本目录里的文件，本步不拉进程问版本"
    );
    assert_eq!(
        detail(&installation, CLAUDE_CONFIG_DIR_KEY),
        Some(DEFAULT_CONFIG_DIR)
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROFILE_KEY),
        Some("/home/test/.claude.json")
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROJECTS_KEY),
        Some(DEFAULT_PROJECTS)
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROJECTS_EXISTS_KEY),
        Some("true")
    );
}

#[tokio::test]
async fn 候选顺序_local_bin_优先于版本目录() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file(LOCAL_BIN, "")
            .file("/home/test/.claude/local/claude", "")
            .file("/opt/homebrew/bin/claude", "")
            .file(format!("{VERSIONS_DIR}/2.1.278"), "")
            .directory(DEFAULT_PROJECTS)
            .executable_search_path(["/usr/bin"])
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(installation.executable.as_deref(), Some(LOCAL_BIN));
    assert_eq!(installation.version, None);
}

#[tokio::test]
async fn 只有版本目录时取最新的一项_version_是文件名() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file(format!("{VERSIONS_DIR}/2.1.100"), "")
            .file(format!("{VERSIONS_DIR}/2.1.278"), "")
            .file(format!("{VERSIONS_DIR}/2.1.9"), "")
            .directory(DEFAULT_PROJECTS)
            .executable_search_path(["/usr/bin"])
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(
        installation.executable.as_deref(),
        Some(format!("{VERSIONS_DIR}/2.1.278").as_str())
    );
    assert_eq!(installation.version.as_deref(), Some("2.1.278"));
}

#[tokio::test]
async fn 版本目录里以点开头的杂项不算候选() {
    // 摆位要小心：`newest_first` 的
    // 比较器把「首段是空串」的名字一律排到数字版本后面，所以 `.DS_Store` 与
    // `2.1.278` 同时在场时，过滤与否都会选中 2.1.278 —— 那样的用例是假绿。
    // 只有当杂项是版本目录里唯一的一项时，漏掉过滤才会把它当成可执行文件。
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file(format!("{VERSIONS_DIR}/.DS_Store"), "")
            .file("/usr/bin/claude", "")
            .directory(DEFAULT_PROJECTS)
            .executable_search_path(["/usr/bin"])
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(
        installation.executable.as_deref(),
        Some("/usr/bin/claude"),
        "杂项不算候选，退回搜索路径"
    );
    assert_eq!(installation.version, None);
}

#[tokio::test]
async fn 显式候选都没有时退回搜索路径_version_仍为空() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .file("/usr/bin/claude", "")
            .directory(DEFAULT_PROJECTS)
            .executable_search_path(["/usr/bin"])
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(installation.executable.as_deref(), Some("/usr/bin/claude"));
    assert_eq!(installation.version, None);
}

#[tokio::test]
async fn claude_config_dir_改变配置目录_档案路径与_projects() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .env(CLAUDE_CONFIG_DIR_ENV, "/custom/claude")
            .file(LOCAL_BIN, "")
            .directory("/custom/claude/projects")
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(
        detail(&installation, CLAUDE_CONFIG_DIR_KEY),
        Some("/custom/claude")
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROFILE_KEY),
        Some("/custom/claude/.claude.json")
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROJECTS_KEY),
        Some("/custom/claude/projects")
    );
    assert_eq!(
        installation.data_directories,
        ["/custom/claude/projects".to_string()]
    );
    assert_eq!(
        adapter()
            .activity(&installation, &platform)
            .unwrap()
            .watched_directories(),
        ["/custom/claude/projects".to_string()]
    );
}

#[tokio::test]
async fn claude_config_dir_是空串时当没设() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .env(CLAUDE_CONFIG_DIR_ENV, "")
            .file(LOCAL_BIN, "")
            .directory(DEFAULT_PROJECTS)
            .build(),
    );

    let installation = detect(&platform).await;

    assert_eq!(
        detail(&installation, CLAUDE_CONFIG_DIR_KEY),
        Some(DEFAULT_CONFIG_DIR)
    );
    assert_eq!(
        detail(&installation, CLAUDE_PROFILE_KEY),
        Some("/home/test/.claude.json")
    );
}

#[tokio::test]
async fn 只有_projects_没有二进制_能读活动_读不了额度() {
    let platform: Arc<dyn Platform> =
        Arc::new(FakePlatform::builder().directory(DEFAULT_PROJECTS).build());

    let installation = detect(&platform).await;

    assert_eq!(installation.executable, None);
    assert!(adapter().quota(&installation, &platform).is_none());
    let activity = adapter()
        .activity(&installation, &platform)
        .expect("有转录就读得了活动");
    assert_eq!(
        activity.watched_directories(),
        [DEFAULT_PROJECTS.to_string()]
    );
}

#[tokio::test]
async fn 只有二进制没有_projects_能读额度_读不了活动() {
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::builder().file(LOCAL_BIN, "").build());

    let installation = detect(&platform).await;

    assert_eq!(
        detail(&installation, CLAUDE_PROJECTS_EXISTS_KEY),
        Some("false")
    );
    assert!(adapter().activity(&installation, &platform).is_none());
    assert!(adapter().quota(&installation, &platform).is_some());
}

#[tokio::test(start_paused = true)]
async fn quota_接线正确_工作目录取_config_dir_账号取_profile_指的档案() {
    // 从引擎进程与读数两头验同一件事，不去读能力对象的私有字段。
    let engine_line = json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": CLAUDE_USAGE_REQUEST_ID,
            "response": {
                "subscription_type": "max",
                "rate_limits_available": true,
                "rate_limits": {"five_hour": {"utilization": 12, "resets_at": null}},
            },
        },
    })
    .to_string();
    let profile = json!({
        "oauthAccount": {
            "organizationType": "claude_max",
            "userRateLimitTier": "default_claude_max_20x",
            "accountUuid": "acct-42",
        },
    })
    .to_string();
    let fake = Arc::new(
        FakePlatform::builder()
            .file(LOCAL_BIN, "")
            .file("/home/test/.claude.json", profile)
            .script(
                LOCAL_BIN,
                Arc::new(move |_: &[String]| {
                    ScriptedProcess::builder()
                        .stdout_lines([engine_line.clone()])
                        .build()
                }),
            )
            .build(),
    );
    let platform: Arc<dyn Platform> = fake.clone();

    let installation = detect(&platform).await;
    let quota = adapter()
        .quota(&installation, &platform)
        .expect("有二进制就读得了额度");
    let reading = QuotaCapability::read(quota.as_ref()).await.unwrap();

    assert_eq!(
        reading.plan.as_deref(),
        Some("max_20x"),
        "档案的细分档位接上了"
    );
    assert_eq!(
        reading.account_id.as_deref(),
        Some("acct-42"),
        "档案路径取的是 details[profile]"
    );
    let started = fake.started();
    assert_eq!(started.len(), 1);
    assert_eq!(
        started[0].working_directory().as_deref(),
        Some(DEFAULT_CONFIG_DIR),
        "工作目录取的是 details[configDir]"
    );
    assert_eq!(started[0].arguments(), Some(claude_usage_arguments()));
    assert_eq!(started[0].environment(), Some(claude_engine_environment()));
    assert_eq!(started[0].stdin_lines(), [CLAUDE_USAGE_REQUEST_LINE]);
}

#[tokio::test]
async fn 二进制与_projects_都没有_没装() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .executable_search_path(["/usr/bin"])
            .build(),
    );

    assert_eq!(adapter().detect(&platform).await.unwrap(), None);
}

#[tokio::test]
async fn projects_exists_键缺席时按存在处理() {
    // 别处手搓的 Installation 没有这个键，只有明确的 "false" 才拒绝。
    let platform: Arc<dyn Platform> = Arc::new(FakePlatform::new());
    let mut installation = Installation::default();
    installation.details.insert(
        CLAUDE_PROJECTS_KEY.to_string(),
        DEFAULT_PROJECTS.to_string(),
    );

    let activity = adapter()
        .activity(&installation, &platform)
        .expect("键缺席按存在处理");
    assert_eq!(
        activity.watched_directories(),
        [DEFAULT_PROJECTS.to_string()]
    );

    // projects 这个键也缺席时才真的没有活动可读。
    assert!(
        adapter()
            .activity(&Installation::default(), &platform)
            .is_none()
    );
}

/// `HOME` 只在常量里出现一次，别的常量都是从它拼的；这条守住它们不走样。
#[tokio::test]
async fn 常量里的_home_与假平台一致() {
    assert_eq!(DEFAULT_CONFIG_DIR, format!("{HOME}/.claude"));
    assert_eq!(DEFAULT_PROJECTS, format!("{DEFAULT_CONFIG_DIR}/projects"));
    assert_eq!(LOCAL_BIN, format!("{HOME}/.local/bin/claude"));
    assert_eq!(VERSIONS_DIR, format!("{HOME}/.local/share/claude/versions"));
}
