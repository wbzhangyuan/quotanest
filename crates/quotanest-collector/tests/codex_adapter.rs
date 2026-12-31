//! `CodexAdapter` 的探测与能力装配，全部用 `FakePlatform`。
//!
//! 末尾两条盖的是容易漏的分支：多个应用目录之间的优先级、
//! `details` 缺 `codexHome` 时的回落。

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use quotanest_collector::agents::codex::adapter::CodexAdapter;
use quotanest_core::domain::{AgentInfo, Installation};
use quotanest_core::ports::{AgentAdapter, Clock, Platform};
use quotanest_core::testing::{FakePlatform, ScriptedProcess};
use serde_json::{Map, Value, json};

mod common;

const APP_CODEX: &str = "/Applications/Codex.app/Contents/Resources/codex";
const APP_CHATGPT: &str = "/Applications/ChatGPT.app/Contents/Resources/codex";
const HOME_APP_CODEX: &str = "/home/test/Applications/Codex.app/Contents/Resources/codex";
const BUN_CODEX: &str = "/home/test/.bun/bin/codex";
const LOCAL_CODEX: &str = "/home/test/.local/bin/codex";
const BREW_CODEX: &str = "/opt/homebrew/bin/codex";
const USR_LOCAL_CODEX: &str = "/usr/local/bin/codex";

/// 一台 macOS 样子的机器，`files` 里那些文件都在。
fn machine(files: &[&str]) -> Arc<FakePlatform> {
    machine_with(files, &[], None)
}

/// 同 [`machine`]，外加环境变量与一个挂在 `executable` 上的脚本。
fn machine_with(
    files: &[&str],
    environment: &[(&str, &str)],
    script: Option<(&str, Arc<ScriptedProcess>)>,
) -> Arc<FakePlatform> {
    let mut builder = FakePlatform::builder()
        .application_directories(["/Applications", "/home/test/Applications"])
        .executable_search_path(["/usr/bin"])
        .files(files.iter().map(|path| (*path, "")));
    for (key, value) in environment {
        builder = builder.env(*key, *value);
    }
    if let Some((executable, process)) = script {
        builder = builder.fixed_script(executable, process);
    }
    Arc::new(builder.build())
}

fn observed_at() -> DateTime<Utc> {
    common::utc(2026, 9, 19, 12, 0, 0)
}

/// 钉死的观测时刻：`reading.observed_at` 要逐字断言，不能让「现在」在读取里漂。
fn clock() -> Arc<dyn Clock> {
    common::fixed_clock(observed_at())
}

/// `detect` 的可执行文件，断言用。
async fn detected_executable(platform: &Arc<dyn Platform>) -> Option<String> {
    CodexAdapter::new(clock())
        .detect(platform)
        .await
        .unwrap()
        .and_then(|installation| installation.executable)
}

fn as_platform(fake: &Arc<FakePlatform>) -> Arc<dyn Platform> {
    fake.clone()
}

#[test]
fn info_的_id_与显示名() {
    assert_eq!(
        *CodexAdapter::new(clock()).info(),
        AgentInfo::new("codex", "Codex")
    );
}

// ==================================================================== detect

#[tokio::test]
async fn codex_app_候选优先于_bun_bin() {
    let platform = as_platform(&machine(&[APP_CODEX, BUN_CODEX]));

    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(APP_CODEX)
    );
}

#[tokio::test]
async fn 同一个目录里两个应用包都在时_codex_app_优先() {
    // 一次摆多个应用包：每次只摆一个的话，把候选目录的顺序颠倒过来也照样绿。
    let platform = as_platform(&machine(&[APP_CODEX, APP_CHATGPT]));

    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(APP_CODEX)
    );
}

#[tokio::test]
async fn chatgpt_app_排在_codex_app_之后_bun_bin_之前() {
    let platform = as_platform(&machine(&[APP_CHATGPT, BUN_CODEX]));

    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(APP_CHATGPT)
    );
}

#[tokio::test]
async fn 应用包都没有时按_bun_local_homebrew_usr_local_的顺序() {
    let platform = as_platform(&machine(&[BUN_CODEX, LOCAL_CODEX, BREW_CODEX]));
    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(BUN_CODEX)
    );

    let platform = as_platform(&machine(&[LOCAL_CODEX, BREW_CODEX, USR_LOCAL_CODEX]));
    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(LOCAL_CODEX)
    );

    let platform = as_platform(&machine(&[BREW_CODEX, USR_LOCAL_CODEX]));
    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(BREW_CODEX)
    );

    let platform = as_platform(&machine(&[USR_LOCAL_CODEX]));
    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(USR_LOCAL_CODEX)
    );
}

#[tokio::test]
async fn 显式候选都没有时落回搜索路径乘以_codex() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .application_directories(["/Applications", "/home/test/Applications"])
            .executable_search_path(["/usr/bin", "/opt/tools"])
            .file("/opt/tools/codex", "")
            .build(),
    );

    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some("/opt/tools/codex")
    );
}

#[tokio::test]
async fn 默认数据目录进_data_directories_与_details_version_为_none() {
    let platform = as_platform(&machine(&[BREW_CODEX]));

    let installation = CodexAdapter::new(clock())
        .detect(&platform)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(installation.data_directories, ["/home/test/.codex"]);
    assert_eq!(
        installation.details,
        BTreeMap::from([("codexHome".to_string(), "/home/test/.codex".to_string())])
    );
    assert_eq!(installation.version, None);
}

#[tokio::test]
async fn codex_home_改变数据目录() {
    let platform = as_platform(&machine_with(
        &[BREW_CODEX],
        &[("CODEX_HOME", "/srv/codex-home")],
        None,
    ));

    let installation = CodexAdapter::new(clock())
        .detect(&platform)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(installation.data_directories, ["/srv/codex-home"]);
    assert_eq!(
        installation.details.get("codexHome").map(String::as_str),
        Some("/srv/codex-home")
    );
}

#[tokio::test]
async fn codex_home_为空串时当没设_仍用默认目录() {
    let platform = as_platform(&machine_with(&[BREW_CODEX], &[("CODEX_HOME", "")], None));

    let installation = CodexAdapter::new(clock())
        .detect(&platform)
        .await
        .unwrap()
        .unwrap();

    assert_eq!(installation.data_directories, ["/home/test/.codex"]);
}

#[tokio::test]
async fn 只有配置文件而无命令和会话时返回_none() {
    let platform = as_platform(&machine(&["/home/test/.codex/config.toml"]));

    assert_eq!(
        CodexAdapter::new(clock()).detect(&platform).await.unwrap(),
        None
    );
}

#[tokio::test]
async fn 候选路径是目录时不算命中() {
    let platform: Arc<dyn Platform> = Arc::new(
        FakePlatform::builder()
            .directory(BREW_CODEX)
            .application_directories(Vec::<String>::new())
            .executable_search_path(Vec::<String>::new())
            .build(),
    );

    assert_eq!(
        CodexAdapter::new(clock()).detect(&platform).await.unwrap(),
        None
    );
}

// ================================================================== 能力装配

#[tokio::test]
async fn activity_读数据目录下的_sessions() {
    let platform = as_platform(&machine(&[BREW_CODEX]));
    let adapter = CodexAdapter::new(clock());
    let installation = adapter.detect(&platform).await.unwrap().unwrap();

    let activity = adapter
        .activity(&installation, &platform)
        .expect("探到二进制就该有活动能力");
    assert_eq!(
        activity.watched_directories(),
        ["/home/test/.codex/sessions".to_string()]
    );
}

#[tokio::test]
async fn activity_在_details_缺_codex_home_时退到默认数据目录() {
    let platform = as_platform(&machine(&[BREW_CODEX]));
    let adapter = CodexAdapter::new(clock());
    let installation = Installation {
        executable: Some("/opt/homebrew/bin/codex".to_string()),
        data_directories: Vec::new(),
        version: None,
        details: BTreeMap::new(),
    };

    let activity = adapter
        .activity(&installation, &platform)
        .expect("缺 details 也该有活动能力");

    assert_eq!(
        activity.watched_directories(),
        ["/home/test/.codex/sessions".to_string()]
    );
}

#[test]
fn quota_在_executable_为_none_时返回_none_不触发空检查() {
    let platform = as_platform(&machine(&[BREW_CODEX]));
    let installation = Installation {
        executable: None,
        data_directories: vec!["/home/test/.codex".to_string()],
        version: None,
        details: BTreeMap::from([("codexHome".to_string(), "/home/test/.codex".to_string())]),
    };

    assert!(
        CodexAdapter::new(clock())
            .quota(&installation, &platform)
            .is_none()
    );
}

#[tokio::test]
async fn quota_拿_detect_出来的可执行文件与_codex_home_起进程() {
    let engine = ScriptedProcess::builder()
        .on_stdin(Arc::new(|line: &str| {
            let Ok(Value::Object(request)) = serde_json::from_str::<Value>(line) else {
                return Vec::new();
            };
            // 通知不回。
            let Some(id) = request.get("id") else {
                return Vec::new();
            };
            let result = if request["method"] == json!("account/rateLimits/read") {
                json!({
                    "rateLimits": {
                        "limitId": "codex",
                        "primary": {"usedPercent": 7, "windowDurationMins": 300},
                        "planType": "plus",
                    },
                    "accountId": "acct-9",
                })
            } else {
                Value::Object(Map::new())
            };
            vec![json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()]
        }))
        .build();
    let fake = machine_with(
        &[BREW_CODEX],
        &[("CODEX_HOME", "/srv/codex-home"), ("PATH", "/usr/bin")],
        Some((BREW_CODEX, engine.clone())),
    );
    let platform = as_platform(&fake);
    let installation = CodexAdapter::new(clock())
        .detect(&platform)
        .await
        .unwrap()
        .unwrap();

    let quota = CodexAdapter::new(clock())
        .quota(&installation, &platform)
        .expect("有可执行文件就该有额度能力");

    let reading = quota.read().await.unwrap();

    assert_eq!(reading.observed_at, observed_at());
    assert_eq!(reading.windows.len(), 1);
    assert_eq!(reading.windows[0].id, "primary");
    assert_eq!(reading.windows[0].used_percent, 7.0);
    assert_eq!(reading.plan.as_deref(), Some("plus"));
    assert_eq!(reading.account_id.as_deref(), Some("acct-9"));

    let started = fake.started();
    assert_eq!(started.len(), 1);
    assert!(Arc::ptr_eq(&started[0], &engine));
    assert_eq!(
        engine.arguments().unwrap(),
        ["app-server", "--listen", "stdio://"]
    );
    assert_eq!(
        engine.working_directory().as_deref(),
        Some("/srv/codex-home")
    );
    let environment = engine.environment().unwrap();
    assert_eq!(
        environment.get("CODEX_HOME").map(String::as_str),
        Some("/srv/codex-home")
    );
    assert_eq!(
        environment.get("PATH").map(String::as_str),
        Some("/usr/bin")
    );
}

// ===================================================== 容易漏的两条分支

#[tokio::test]
async fn 应用目录在外层_applications_先于_home_applications() {
    // 候选顺序是「目录最外层、应用包在内层」：/Applications 里的 ChatGPT.app
    // 要赢过 ~/Applications 里的 Codex.app。
    let platform = as_platform(&machine(&[HOME_APP_CODEX, APP_CHATGPT]));

    assert_eq!(
        detected_executable(&platform).await.as_deref(),
        Some(APP_CHATGPT)
    );
}

#[tokio::test]
async fn details_缺_codex_home_时回落到环境变量() {
    // 别处手搓的 Installation 可能没有 details；此时按平台重新算一次。
    let engine = ScriptedProcess::new();
    let fake = machine_with(
        &[BREW_CODEX],
        &[("CODEX_HOME", "/srv/codex-home")],
        Some((BREW_CODEX, engine.clone())),
    );
    let platform = as_platform(&fake);
    let installation = Installation {
        executable: Some(BREW_CODEX.to_string()),
        ..Installation::default()
    };

    let quota = CodexAdapter::new(clock())
        .quota(&installation, &platform)
        .expect("有可执行文件就该有额度能力");
    // 起一次进程就够了：这条只看工作目录与环境，引擎永不答复。
    let _ = tokio::time::timeout(std::time::Duration::from_millis(50), quota.read()).await;

    assert_eq!(
        engine.working_directory().as_deref(),
        Some("/srv/codex-home")
    );
    assert_eq!(
        engine.environment().unwrap().get("CODEX_HOME").cloned(),
        Some("/srv/codex-home".to_string())
    );
}

#[tokio::test]
async fn 新版桌面入口兼容两种名称和两个安装目录且优先于独立命令() {
    for directory in ["/Applications", "/home/test/Applications"] {
        for bundle in ["Codex.app", "ChatGPT.app"] {
            let base = format!("{directory}/{bundle}/Contents/Resources");
            let new = format!("{base}/codex-cli/bin/codex");
            let old = format!("{base}/codex");
            for candidates in [vec![new.as_str()], vec![&new, &old, BREW_CODEX]] {
                let platform = as_platform(&machine(&candidates));
                assert_eq!(
                    detected_executable(&platform).await.as_deref(),
                    Some(new.as_str())
                );
            }
        }
    }
}

#[tokio::test]
async fn 仅有桌面转录时实际采集用量且不拉起额度进程() {
    let log = include_str!(
        "../../../fixtures/codex/sessions/2026/09/19/rollout-2026-09-19T03-00-00-01a09597-a654-73d2-9e76-ed171620de16.jsonl"
    );
    for home in ["/home/test/.codex", "/custom/codex"] {
        let path = format!(
            "{home}/sessions/rollout-2026-09-19T03-00-00-01a09597-a654-73d2-9e76-ed171620de16.jsonl"
        );
        let fake = Arc::new(
            FakePlatform::builder()
                .env("CODEX_HOME", home)
                .file(&path, log)
                .build(),
        );
        let platform = as_platform(&fake);
        let adapter = CodexAdapter::new(clock());
        let installation = adapter.detect(&platform).await.unwrap().unwrap();
        assert!(adapter.quota(&installation, &platform).is_none());
        let activity = adapter.activity(&installation, &platform).unwrap();
        let batch = activity.collect(observed_at(), &|_| None).await.unwrap();
        assert_eq!(
            batch
                .evidence
                .iter()
                .filter(|e| matches!(
                    e.kind,
                    quotanest_core::domain::EvidenceKind::TokensUsed { .. }
                ))
                .count(),
            1
        );
        assert!(fake.started().is_empty());
    }
}
