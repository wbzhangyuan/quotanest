//! 通过实际随附入口和登记重载验证升级，插件包与历史哨兵均使用隔离目录。
use quotanest_desktop::{platform::plugin_platform, plugins::Host};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};
use zyglance_plugin_sdk::package::{Package, sha256};

const USAGE: &str = "usage";
const SETTINGS: &str = r#"{"sentinel":"settings"}"#;
const HISTORY: &str = r#"{"records":[],"active":null}"#;

fn bundled(id: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/plugin-packages")
        .join(format!("{id}.qn"))
}

fn host(root: &Path) -> Host {
    Host::open(root.into(), plugin_platform(), Arc::new(|_, _| {})).unwrap()
}

fn parse(path: &Path) -> Package {
    Package::read(&fs::read(path).unwrap(), &plugin_platform()).unwrap()
}

fn variant(root: &Path, label: &str, version: &str, overrides: Value) -> PathBuf {
    let output = root.join(format!("{label}.qn"));
    // 沿用 ZIP_STORED 与真实工作进程，夹具在当前平台构建，错误只注入测试包。
    let script = r#"
import hashlib, json, sys, zipfile
usage, pomodoro, output, label, version, overrides = sys.argv[1:]
options = json.loads(overrides)
with zipfile.ZipFile(usage) as z:
    files = {name: z.read(name) for name in z.namelist()}
manifest = json.loads(files.pop('plugin.json'))
manifest['version'] = version
files[manifest['ui']] += ('\n// ' + label).encode()
worker = options.pop('worker', None)
bad_integrity = options.pop('bad_integrity', False)
long_manifest = options.pop('long_manifest', False)
manifest.update(options)
if long_manifest:
    manifest['contributions'][0]['title'] = 'A' * (65 * 1024)
if worker:
    manifest['permissions'].append('background')
    with zipfile.ZipFile(pomodoro) as z:
        manifest['backend'] = json.loads(z.read('plugin.json'))['backend']
        files[manifest['backend']] = z.read(manifest['backend']) if worker == 'real' else b'invalid executable'
manifest['files'] = {name: hashlib.sha256(content).hexdigest() for name, content in files.items()}
if bad_integrity:
    files[manifest['ui']] += b'changed after hashing'
files['plugin.json'] = json.dumps(manifest).encode()
with zipfile.ZipFile(output, 'w', compression=zipfile.ZIP_STORED) as z:
    for name, content in files.items():
        info = zipfile.ZipInfo(name)
        info.create_system = 3
        info.external_attr = 0o100700 << 16
        z.writestr(info, content)
"#;
    assert!(
        Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../tools/run-python.mjs"
            ))
            .args(["-c", script])
            .arg(bundled(USAGE))
            .arg(bundled("pomodoro"))
            .arg(&output)
            .args([label, version, &overrides.to_string()])
            .status()
            .unwrap()
            .success()
    );
    output
}

fn assert_usage(host: &Host, expected: &Package, enabled: bool) {
    let registered = host
        .list()
        .into_iter()
        .find(|plugin| plugin.manifest.id == USAGE)
        .unwrap();
    assert_eq!(registered.manifest.version, expected.manifest.version);
    assert_eq!(registered.digest, expected.digest);
    assert_eq!(registered.enabled, enabled);
    assert_eq!(registered.running, enabled);
    assert!(registered.error.is_none(), "{:?}", registered.error);
    if enabled {
        let javascript = host.assets(USAGE).unwrap().javascript;
        assert_eq!(javascript.as_bytes(), expected.files[&expected.manifest.ui]);
        assert_eq!(
            sha256(javascript.as_bytes()),
            expected.manifest.files[&expected.manifest.ui]
        );
    } else {
        assert!(host.assets(USAGE).is_err());
    }
}

fn save_sentinels(root: &Path) {
    let data = root.join("plugins/data/usage");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("settings.json"), SETTINGS).unwrap();
    fs::write(data.join("history.json"), HISTORY).unwrap();
}

fn assert_sentinels(root: &Path) {
    let data = root.join("plugins/data/usage");
    assert_eq!(
        fs::read_to_string(data.join("settings.json")).unwrap(),
        SETTINGS
    );
    assert_eq!(
        fs::read_to_string(data.join("history.json")).unwrap(),
        HISTORY
    );
}

#[tokio::test]
async fn bundled_enabled_usage_upgrades_assets_and_persists_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old", "0.1.14", json!({}));
    let bundle = bundled(USAGE);
    let candidate = parse(&bundle);
    let manifest: Value =
        serde_json::from_str(include_str!("../../../../plugins/usage/plugin.json")).unwrap();
    assert_eq!(
        candidate.manifest.version,
        manifest["version"].as_str().unwrap()
    );
    assert_eq!(candidate.manifest.data_version, 1);
    assert_ne!(
        parse(&old).manifest.files[&candidate.manifest.ui],
        candidate.manifest.files[&candidate.manifest.ui]
    );
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &old, true, false)
        .await
        .unwrap();
    assert_usage(&previous, &parse(&old), true);
    assert_eq!(
        fs::read_to_string(root.join("plugins/bundled.json")).unwrap(),
        r#"["usage"]"#
    );
    save_sentinels(root);
    drop(previous);

    let mut upgraded = host(root);
    upgraded
        .seed_bundle(USAGE, &bundle, false, false)
        .await
        .unwrap();
    upgraded.boot().await;
    assert_usage(&upgraded, &candidate, true);
    assert_sentinels(root);
    drop(upgraded);

    let mut reopened = host(root);
    reopened
        .seed_bundle(USAGE, &bundle, false, false)
        .await
        .unwrap();
    reopened.boot().await;
    assert_usage(&reopened, &candidate, true);
    assert_sentinels(root);
}

#[tokio::test]
async fn bundled_disabled_usage_upgrades_without_starting_or_exposing_assets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old", "0.1.14", json!({}));
    let candidate = variant(
        root,
        "requires-no-start",
        "0.1.15",
        json!({"worker":"invalid"}),
    );
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &old, true, false)
        .await
        .unwrap();
    previous.set_enabled(USAGE, false).await.unwrap();
    save_sentinels(root);
    drop(previous);

    let mut upgraded = host(root);
    upgraded
        .seed_bundle(USAGE, &candidate, false, false)
        .await
        .unwrap();
    upgraded.boot().await;
    assert_ne!(parse(&old).digest, parse(&candidate).digest);
    assert_usage(&upgraded, &parse(&candidate), false);
    assert_usage(&host(root), &parse(&candidate), false);
    assert_sentinels(root);
}

#[tokio::test]
async fn bundled_usage_respects_uninstall_marker_and_legacy_pomodoro_default() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &bundled(USAGE), true, false)
        .await
        .unwrap();
    previous.uninstall(USAGE).await.unwrap();
    drop(previous);
    let mut reopened = host(root);
    for id in [USAGE, "pomodoro"] {
        // usage 有卸载标记，旧注册表也表明不应重装番茄钟，因此不读候选文件。
        reopened
            .seed_bundle(id, &root.join("unused.qn"), false, true)
            .await
            .unwrap();
    }
    reopened.boot().await;
    assert!(reopened.list().is_empty());
    assert!(!root.join("plugins/registry.json.tmp").exists());
}

#[tokio::test]
async fn bundled_usage_preserves_same_version_build_metadata_and_newer_package() {
    let bundle = bundled(USAGE);
    let version = parse(&bundle).manifest.version;
    let major: u64 = version.split('.').next().unwrap().parse().unwrap();
    for version in [
        format!("{version}+local"),
        format!("{}.0.0", major + 1),
        version,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let prior = variant(root, "installed", &version, json!({}));
        let mut previous = host(root);
        previous
            .seed_bundle(USAGE, &prior, true, false)
            .await
            .unwrap();
        drop(previous);
        let registry = root.join("plugins/registry.json");
        let before = fs::read(&registry).unwrap();

        let mut reopened = host(root);
        reopened
            .seed_bundle(USAGE, &bundle, false, false)
            .await
            .unwrap();
        reopened.boot().await;
        assert_usage(&reopened, &parse(&prior), true);
        assert_eq!(fs::read(registry).unwrap(), before);
    }
}

#[tokio::test]
async fn bundled_usage_skips_existing_development_snapshot_with_or_without_marker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let development = root.join("development");
    parse(&variant(root, "development", "0.1.14", json!({})))
        .write_to(&development)
        .unwrap();
    let dev_package = Package::from_directory(&development, &plugin_platform()).unwrap();
    let mut previous = host(root);
    previous.load_directory(&development).await.unwrap();
    previous.set_enabled(USAGE, true).await.unwrap();
    drop(previous);
    let registry = root.join("plugins/registry.json");
    let before = fs::read(&registry).unwrap();

    for bundle in [bundled(USAGE), root.join("unused.qn")] {
        let mut reopened = host(root);
        reopened
            .seed_bundle(USAGE, &bundle, false, false)
            .await
            .unwrap();
        reopened.boot().await;
        assert_usage(&reopened, &dev_package, true);
        assert_eq!(fs::read(&registry).unwrap(), before);
    }
}

#[tokio::test]
async fn bundled_usage_upgrades_unmarked_manual_package_with_large_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let manual = variant(root, "manual", "0.1.14", json!({"long_manifest":true}));
    let package = parse(&manual);
    assert!(package.files["plugin.json"].len() > 64 * 1024);
    let mut previous = host(root);
    previous.install(&fs::read(&manual).unwrap()).await.unwrap();
    assert_usage(&previous, &package, true);
    assert!(!root.join("plugins/bundled.json").exists());
    drop(previous);

    let mut reopened = host(root);
    reopened
        .seed_bundle(USAGE, &bundled(USAGE), false, false)
        .await
        .unwrap();
    reopened.boot().await;
    assert_usage(&reopened, &parse(&bundled(USAGE)), true);
    assert_eq!(
        fs::read_to_string(root.join("plugins/bundled.json")).unwrap(),
        r#"["usage"]"#
    );
}

#[tokio::test]
async fn bundled_usage_rejects_integrity_platform_api_and_data_mismatches() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old", "0.1.14", json!({}));
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &old, true, false)
        .await
        .unwrap();
    save_sentinels(root);
    drop(previous);
    let registry = root.join("plugins/registry.json");
    let before = fs::read(&registry).unwrap();

    for (label, overrides, expected) in [
        ("integrity", json!({"bad_integrity":true}), "SHA-256"),
        (
            "platform",
            json!({"platforms":["other-platform"]}),
            "运行平台不兼容",
        ),
        ("api", json!({"apiVersion":"^2.0.0"}), "平台接口版本"),
        (
            "data",
            json!({"dataVersion":2}),
            "禁止降级插件或改变数据版本",
        ),
    ] {
        let candidate = variant(root, label, "0.1.15", overrides);
        let mut reopened = host(root);
        let error = reopened
            .seed_bundle(USAGE, &candidate, false, false)
            .await
            .unwrap_err();
        assert!(error.contains(expected), "{label}: {error}");
        reopened.boot().await;
        assert_usage(&reopened, &parse(&old), true);
        assert_eq!(fs::read(&registry).unwrap(), before);
        assert_sentinels(root);
    }
}

#[tokio::test]
async fn bundled_usage_restores_running_worker_and_receipt_after_candidate_start_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old-worker", "0.1.14", json!({"worker":"real"}));
    let candidate = variant(
        root,
        "invalid-worker",
        "0.1.15",
        json!({"worker":"invalid"}),
    );
    let mut first = host(root);
    first.seed_bundle(USAGE, &old, true, false).await.unwrap();
    first.shutdown().await.unwrap();
    save_sentinels(root);
    drop(first);
    let registry = root.join("plugins/registry.json");
    let before = fs::read(&registry).unwrap();
    for worker_started in [false, true] {
        let mut reopened = host(root);
        if worker_started {
            reopened.boot().await;
            assert_usage(&reopened, &parse(&old), true);
        }
        let error = reopened
            .seed_bundle(USAGE, &candidate, false, false)
            .await
            .unwrap_err();
        // 平台可能拒绝启动，或进程先于握手结束并关闭输入管道。
        assert!(error.contains("已恢复安装前状态"), "{error}");
        assert!(
            error.contains("插件后台无法启动")
                || error.contains("插件已退出或响应过大")
                || error.contains("Broken pipe"),
            "{error}"
        );
        println!("旧后台启动状态 {worker_started}，新版本失败原因：{error}");
        reopened.boot().await;
        assert_usage(&reopened, &parse(&old), true);
        assert!(reopened.call(USAGE, "snapshot", Value::Null).await.is_ok());
        assert_sentinels(root);
        assert_eq!(fs::read(&registry).unwrap(), before);
        reopened.shutdown().await.unwrap();
    }
    let mut restarted = host(root);
    restarted.boot().await;
    assert_usage(&restarted, &parse(&old), true);
    restarted.shutdown().await.unwrap();
}

#[tokio::test]
async fn bundled_usage_reports_failed_rollback_when_old_worker_cannot_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old-worker", "0.1.14", json!({"worker":"real"}));
    let candidate = variant(
        root,
        "invalid-worker",
        "0.1.15",
        json!({"worker":"invalid"}),
    );
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &old, true, false)
        .await
        .unwrap();
    previous.shutdown().await.unwrap();
    drop(previous);
    let registry = root.join("plugins/registry.json");
    let before = fs::read(&registry).unwrap();
    let history = root.join("plugins/data/usage/history.json");
    fs::write(&history, "broken fixture").unwrap();

    let mut reopened = host(root);
    let error = reopened
        .seed_bundle(USAGE, &candidate, false, false)
        .await
        .unwrap_err();
    assert!(error.contains("恢复旧版本失败"), "{error}");
    let restored = &reopened.list()[0];
    assert!(restored.enabled && !restored.running && restored.error.is_some());
    assert_eq!(restored.digest, parse(&old).digest);
    assert_eq!(fs::read(&registry).unwrap(), before);
    assert_eq!(fs::read_to_string(history).unwrap(), "broken fixture");
}

#[tokio::test]
async fn bundled_usage_keeps_old_assets_on_candidate_cache_or_registry_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let old = variant(root, "old", "0.1.14", json!({}));
    let mut previous = host(root);
    previous
        .seed_bundle(USAGE, &old, true, false)
        .await
        .unwrap();
    save_sentinels(root);
    drop(previous);
    let registry = root.join("plugins/registry.json");
    let before = fs::read(&registry).unwrap();
    let candidate = bundled(USAGE);

    fs::create_dir(root.join("plugins/registry.json.tmp")).unwrap();
    let mut reopened = host(root);
    let error = reopened
        .seed_bundle(USAGE, &candidate, false, false)
        .await
        .unwrap_err();
    assert!(error.contains("已恢复安装前状态"), "{error}");
    assert_usage(&reopened, &parse(&old), true);
    assert_eq!(fs::read(&registry).unwrap(), before);

    let package = parse(&candidate);
    let cached_asset = root
        .join("plugins/packages")
        .join(&package.digest)
        .join(&package.manifest.ui);
    fs::write(cached_asset, "corrupt cache").unwrap();
    let error = reopened
        .seed_bundle(USAGE, &candidate, false, false)
        .await
        .unwrap_err();
    assert!(error.contains("插件包缓存损坏"), "{error}");
    assert_usage(&reopened, &parse(&old), true);
    assert_eq!(fs::read(registry).unwrap(), before);
    assert_sentinels(root);
}
