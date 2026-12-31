//! 使用真实插件包及独立后台，验证宿主安装与生命周期，数据全部在临时目录。
use quotanest_desktop::plugins::{EventSink, Host};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

fn package_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/plugin-packages/pomodoro.qn")
}
fn package() -> Vec<u8> {
    std::fs::read(package_path()).expect("先执行 python3 tools/plugin.py build plugins/pomodoro")
}
fn host(config: PathBuf) -> Host {
    Host::open(
        config,
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap()
}
fn variant(root: &std::path::Path, version: &str, bad_worker: bool, data_version: u32) -> Vec<u8> {
    let output = root.join(format!("variant-{version}-{data_version}-{bad_worker}.qn"));
    let script = r#"
import hashlib,json,sys,zipfile
src,out,version,bad,data_version=sys.argv[1:]
with zipfile.ZipFile(src) as z: files={n:z.read(n) for n in z.namelist()}
m=json.loads(files['plugin.json']);m['version']=version;m['dataVersion']=int(data_version)
if bad=='true': files[m['backend']]=b'not an executable'
m['files']={n:hashlib.sha256(b).hexdigest() for n,b in files.items() if n!='plugin.json'}
files['plugin.json']=json.dumps(m).encode()
with zipfile.ZipFile(out,'w',compression=zipfile.ZIP_STORED) as z:
 for n,b in files.items():
  info=zipfile.ZipInfo(n);info.create_system=3;info.external_attr=0o100700<<16;z.writestr(info,b)
"#;
    assert!(
        std::process::Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../tools/run-python.mjs"
            ))
            .args(["-c", script])
            .arg(package_path())
            .arg(&output)
            .arg(version)
            .arg(bad_worker.to_string())
            .arg(data_version.to_string())
            .status()
            .unwrap()
            .success()
    );
    std::fs::read(output).unwrap()
}

#[tokio::test]
async fn install_auto_enables_close_view_stop_reinstall_preserves_actual_history() {
    let directory = tempfile::tempdir().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    let sink: EventSink = Arc::new(move |id, event| {
        captured
            .lock()
            .unwrap()
            .push((id.to_string(), event.name.clone()))
    });
    let mut host = Host::open(
        directory.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        sink,
    )
    .unwrap();
    host.install(&package()).await.unwrap();
    assert!(host.list()[0].enabled && host.list()[0].running);
    assert!(host.call("pomodoro", "snapshot", json!(null)).await.is_ok());
    assert!(
        host.assets("pomodoro")
            .unwrap()
            .javascript
            .contains("mount")
    );
    let first = host
        .call("pomodoro", "action", json!({"action":"start"}))
        .await
        .unwrap();
    // 不挂载任何 UI，也不调用 tick；独立后台仍有自己的时钟。
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let after = host
        .call("pomodoro", "snapshot", json!(null))
        .await
        .unwrap();
    assert_eq!(first["active"]["deadline"], after["active"]["deadline"]);
    assert!(
        host.call("pomodoro", "host.stop", json!(null))
            .await
            .is_err()
    );
    host.call("pomodoro", "settings.set", json!({"value":"retained"}))
        .await
        .unwrap();
    host.set_enabled("pomodoro", false).await.unwrap();
    assert!(!host.list()[0].running);
    let bytes = std::fs::read(directory.path().join("pomodoro-history.json")).unwrap();
    let archive: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert!(archive["active"].is_null());
    assert!(
        archive["records"][0]["endedAt"].as_i64().unwrap()
            - archive["records"][0]["startedAt"].as_i64().unwrap()
            >= 1000
    );
    host.uninstall("pomodoro").await.unwrap();
    assert!(host.list().is_empty());
    assert_eq!(
        std::fs::read(directory.path().join("pomodoro-history.json")).unwrap(),
        bytes
    );
    host.install(&package()).await.unwrap();
    assert!(host.list()[0].enabled && host.list()[0].running);
    let reopened = host
        .call("pomodoro", "snapshot", json!(null))
        .await
        .unwrap();
    assert_eq!(reopened["records"], archive["records"]);
    assert!(reopened["active"].is_null());
    assert_eq!(
        host.call("pomodoro", "settings.get", json!(null))
            .await
            .unwrap()["value"],
        "retained"
    );
    host.shutdown().await.unwrap();
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|(_, name)| name == "snapshot")
    );
}

#[tokio::test]
async fn upgrade_rolls_back_failed_worker_and_rejects_incompatible_data() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path().into());
    host.install(&package()).await.unwrap();
    host.set_enabled("pomodoro", true).await.unwrap();
    let installed = &host.list()[0];
    let original = installed.digest.clone();
    let data_version = installed.manifest.data_version;
    // 从实际构建包递增。固定版本会随插件升级变成同版本重装。
    let release = installed.manifest.version.split(['-', '+']).next().unwrap();
    let (prefix, patch) = release.rsplit_once('.').unwrap();
    let upgrade = format!("{prefix}.{}", patch.parse::<u64>().unwrap() + 1);
    let broken = variant(directory.path(), &upgrade, true, data_version);
    assert!(
        host.install(&broken)
            .await
            .unwrap_err()
            .contains("已恢复安装前状态")
    );
    assert_eq!(host.list()[0].digest, original);
    assert!(host.list()[0].running);
    assert!(host.call("pomodoro", "snapshot", json!(null)).await.is_ok());
    let updated = variant(directory.path(), &upgrade, false, data_version);
    host.install(&updated).await.unwrap();
    assert_eq!(host.list()[0].manifest.version, upgrade);
    assert!(host.list()[0].running);
    assert!(host.install(&package()).await.is_err());
    assert!(
        host.install(&variant(
            directory.path(),
            &upgrade,
            false,
            data_version + 1
        ))
        .await
        .is_err()
    );
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn corrupt_history_is_never_overwritten_and_empty_platform_still_runs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pomodoro-history.json");
    std::fs::write(&path, b"corrupted original").unwrap();
    let mut host = host(directory.path().into());
    assert!(host.list().is_empty());
    host.tick().await;
    assert!(host.install(&package()).await.is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"corrupted original");
    assert!(host.list().is_empty());
}

#[tokio::test]
async fn reinstall_disabled_plugin_enables_it_and_failed_upgrade_keeps_it_disabled() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path().into());
    host.install(&package()).await.unwrap();
    host.set_enabled("pomodoro", false).await.unwrap();
    let original = host.list()[0].digest.clone();
    let registry = std::fs::read(directory.path().join("plugins/registry.json")).unwrap();
    assert!(
        host.install(&variant(directory.path(), "0.1.2", true, 1))
            .await
            .is_err()
    );
    let restored = &host.list()[0];
    assert_eq!(restored.digest, original);
    assert!(!restored.enabled && !restored.running);
    assert_eq!(
        std::fs::read(directory.path().join("plugins/registry.json")).unwrap(),
        registry
    );
    host.install(&package()).await.unwrap();
    assert!(host.list()[0].enabled && host.list()[0].running);
    assert!(host.call("pomodoro", "snapshot", json!(null)).await.is_ok());
    host.shutdown().await.unwrap();
}

#[tokio::test]
async fn first_install_start_or_registry_failure_leaves_no_installed_plugin() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path().into());
    assert!(
        host.install(&variant(directory.path(), "0.1.2", true, 1))
            .await
            .is_err()
    );
    assert!(host.list().is_empty());
    assert!(!directory.path().join("plugins/registry.json").exists());
    std::fs::create_dir(directory.path().join("plugins/registry.json.tmp")).unwrap();
    assert!(host.install(&package()).await.is_err());
    assert!(host.list().is_empty());
    assert!(!directory.path().join("plugins/registry.json").exists());
    assert!(
        host.call("pomodoro", "snapshot", json!(null))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn failed_install_registry_write_restores_disabled_version() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path().into());
    host.install(&package()).await.unwrap();
    host.set_enabled("pomodoro", false).await.unwrap();
    let original = host.list()[0].digest.clone();
    let registry = std::fs::read(directory.path().join("plugins/registry.json")).unwrap();
    std::fs::create_dir(directory.path().join("plugins/registry.json.tmp")).unwrap();
    assert!(
        host.install(&variant(directory.path(), "0.1.2", false, 1))
            .await
            .is_err()
    );
    assert_eq!(host.list()[0].digest, original);
    assert!(!host.list()[0].enabled && !host.list()[0].running);
    assert_eq!(
        std::fs::read(directory.path().join("plugins/registry.json")).unwrap(),
        registry
    );
}

#[test]
fn inspect_checks_qn_extension_and_content_without_installing() {
    use quotanest_desktop::plugins::plugin_inspect;
    let bytes = package();
    let manifest = plugin_inspect("番茄钟.QN".into(), bytes.clone()).unwrap();
    assert_eq!(manifest.id, "pomodoro");
    assert!(
        plugin_inspect("pomodoro.zip".into(), bytes)
            .unwrap_err()
            .contains(".qn")
    );
    assert!(plugin_inspect("fake.qn".into(), b"not a plugin".to_vec()).is_err());
}

#[tokio::test]
async fn settings_save_failure_keeps_previous_registry_and_installed_assets() {
    let directory = tempfile::tempdir().unwrap();
    let mut host = host(directory.path().into());
    host.install(&package()).await.unwrap();
    host.set_enabled("pomodoro", false).await.unwrap();
    std::fs::create_dir(directory.path().join("plugins/registry.json.tmp")).unwrap();
    assert!(host.set_enabled("pomodoro", true).await.is_err());
    assert!(!host.list()[0].enabled);
    assert!(!host.list()[0].running);
    assert!(
        Host::open(
            directory.path().into(),
            quotanest_desktop::platform::plugin_platform(),
            Arc::new(|_, _| {})
        )
        .unwrap()
        .list()
        .iter()
        .all(|p| !p.enabled)
    );
}

#[tokio::test]
async fn developer_directory_is_an_independent_snapshot_and_ui_needs_no_worker() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("dev");
    std::fs::create_dir(&source).unwrap();
    let javascript = b"export function mount(target) { target.textContent = 'Independent'; return () => target.replaceChildren(); }";
    let manifest = json!({"id":"independent-card","name":"Independent","version":"0.1.0","apiVersion":"^1.0.0","dataVersion":1,"platforms":[quotanest_desktop::platform::plugin_platform()],"ui":"index.js","css":null,"backend":null,"permissions":[],"dependencies":{},"contributions":[{"id":"card","slot":"popover","title":"Independent"}],"files":{"index.js":zyglance_plugin_sdk::package::sha256(javascript)}});
    std::fs::write(
        source.join("plugin.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(source.join("index.js"), javascript).unwrap();
    let mut host = host(directory.path().join("config"));
    host.load_directory(&source).await.unwrap();
    assert!(!host.list()[0].enabled);
    host.set_enabled("independent-card", true).await.unwrap();
    assert!(host.list()[0].enabled);
    assert!(host.list()[0].running);
    std::fs::write(source.join("index.js"), b"changed source").unwrap();
    assert!(
        host.assets("independent-card")
            .unwrap()
            .javascript
            .contains("Independent")
    );
    assert!(host.load_directory(&source).await.is_err());
    assert!(
        host.call("independent-card", "settings.set", json!({}))
            .await
            .is_err()
    );
    host.uninstall("independent-card").await.unwrap();
    assert!(host.list().is_empty());
}

#[tokio::test]
async fn restart_keeps_enabled_registry_and_actual_history_without_resuming() {
    let directory = tempfile::tempdir().unwrap();
    let mut first = host(directory.path().into());
    first.install(&package()).await.unwrap();
    assert!(first.list()[0].enabled && first.list()[0].running);
    first
        .call("pomodoro", "action", json!({"action":"start"}))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    first.shutdown().await.unwrap();
    let original = std::fs::read(directory.path().join("pomodoro-history.json")).unwrap();
    let mut restarted = host(directory.path().into());
    restarted.boot().await;
    assert!(restarted.list()[0].enabled && restarted.list()[0].running);
    assert!(
        restarted
            .call("pomodoro", "snapshot", json!(null))
            .await
            .unwrap()["active"]
            .is_null()
    );
    assert_eq!(
        std::fs::read(directory.path().join("pomodoro-history.json")).unwrap(),
        original
    );
    restarted.shutdown().await.unwrap();
}

#[tokio::test]
async fn large_history_is_paged_and_legacy_overflow_does_not_stop_worker() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pomodoro-history.json");
    let record = json!({"phase":"focus","startedAt":1_700_000_000_000i64,"endedAt":1_700_001_500_000i64,"completed":true});
    let records = vec![record; 110_000];
    let bytes = serde_json::to_vec(&json!({"records":records,"active":null})).unwrap();
    assert!(bytes.len() > zyglance_plugin_sdk::MAX_MESSAGE_BYTES);
    std::fs::write(&path, &bytes).unwrap();
    let mut host = host(directory.path().into());
    host.install(&package()).await.unwrap();
    host.set_enabled("pomodoro", true).await.unwrap();
    let state = host.call("pomodoro", "state", json!(null)).await.unwrap();
    assert_eq!(state["recordCount"], 110_000);
    assert_eq!(state["records"], json!([]));
    let mut offset = 0;
    while offset < 110_000 {
        let page = host
            .call(
                "pomodoro",
                "history",
                json!({"offset":offset,"limit":1024,"total":110_000}),
            )
            .await
            .unwrap();
        let rows = page["records"].as_array().unwrap();
        assert!(!rows.is_empty() && rows.len() <= 1024);
        assert_eq!(*rows, records[offset..offset + rows.len()]);
        offset = page["next"].as_u64().unwrap() as usize;
    }
    assert!(
        host.call("pomodoro", "snapshot", json!(null))
            .await
            .unwrap_err()
            .contains("分页读取")
    );
    assert!(host.list()[0].running);
    assert!(
        host.call(
            "pomodoro",
            "action",
            json!({"action":"break","compact":true})
        )
        .await
        .is_ok()
    );
    assert!(
        host.call(
            "pomodoro",
            "history",
            json!({"offset":0,"limit":1025,"total":110_000})
        )
        .await
        .is_err()
    );
    assert!(host.call("pomodoro", "state", json!(null)).await.is_ok());
    host.shutdown().await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[tokio::test]
async fn capability_gates_isolate_plugins_and_wait_for_inflight_calls() {
    use quotanest_desktop::plugins::OperationGates;
    let gates = OperationGates::default();
    let calendar = gates.for_plugin("calendar").read_owned().await;
    assert!(gates.for_plugin("usage").try_write_owned().is_ok());
    assert!(gates.for_plugin("calendar").try_write_owned().is_err());
    let same = gates.for_plugin("calendar");
    drop(calendar);
    assert!(same.try_write_owned().is_ok());
    let running = gates.admission.read().await;
    assert!(gates.admission.try_write().is_err());
    drop(running);
    let inflight = gates.enter().await.unwrap();
    gates.close();
    assert!(gates.enter().await.is_err());
    drop(inflight);
    assert!(gates.enter().await.is_err());
}
