use quotanest_desktop::{
    plugin_capabilities::{display_report, event_permission, permission},
    plugins::Host,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

fn package(id: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../../target/plugin-packages/{id}.qn"))
}

#[tokio::test]
async fn bundles_authorize_only_declared_capabilities_and_revoke_native_contributions() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    for id in ["calendar", "usage", "system", "notch"] {
        host.seed_bundle(id, &package(id), false, false)
            .await
            .unwrap();
    }
    assert_eq!(host.list().len(), 4);
    // 默认仅启用 usage 插件，其余内置插件默认关闭
    assert!(
        host.list()
            .iter()
            .find(|p| p.manifest.id == "usage")
            .unwrap()
            .enabled
    );
    assert!(
        !host
            .list()
            .iter()
            .find(|p| p.manifest.id == "calendar")
            .unwrap()
            .enabled
    );
    assert!(
        !host
            .list()
            .iter()
            .find(|p| p.manifest.id == "system")
            .unwrap()
            .enabled
    );
    assert!(
        !host
            .list()
            .iter()
            .find(|p| p.manifest.id == "notch")
            .unwrap()
            .enabled
    );
    // 手动启用其余插件后验证权限隔离与原生指标聚合
    for id in ["calendar", "system", "notch"] {
        host.set_enabled(id, true).await.unwrap();
    }
    assert!(host.authorize("calendar", "calendar.read").is_ok());
    assert!(host.authorize("calendar", "usage.read").is_err());
    assert!(host.authorize("usage", "calendar.read").is_err());
    assert!(host.authorize("usage", "usage.export").is_ok());
    assert!(host.authorize("usage", "notifications.read").is_err());
    assert!(host.authorize("usage", "notifications.send").is_err());
    assert!(host.authorize("calendar", "notifications.send").is_err());
    assert!(host.authorize("system", "notch.control").is_err());
    assert_eq!(host.native_metrics().len(), 11);
    assert!(host.native_metrics().contains("disk"));
    assert!(host.native_metrics().contains("antigravity"));
    assert!(host.native_permissions().contains("notch.control"));
    host.set_enabled("system", false).await.unwrap();
    assert!(!host.native_metrics().contains("cpu"));
    assert!(!host.native_metrics().contains("disk"));
    assert!(host.native_metrics().contains("codex"));
    assert!(host.authorize("system", "system.read").is_err());
    host.set_enabled("usage", false).await.unwrap();
    assert!(!host.native_metrics().contains("antigravity"));
    host.set_enabled("notch", false).await.unwrap();
    assert!(!host.native_permissions().contains("notch.control"));
    host.uninstall("calendar").await.unwrap();
    drop(host);
    let mut reopened = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    reopened
        .seed_bundle("calendar", &package("calendar"), false, false)
        .await
        .unwrap();
    assert!(!reopened.list().iter().any(|p| p.manifest.id == "calendar"));
    reopened
        .seed_bundle("system", &package("system"), false, false)
        .await
        .unwrap();
    assert!(
        !reopened
            .list()
            .iter()
            .find(|p| p.manifest.id == "system")
            .unwrap()
            .enabled
    );
    assert!(reopened.authorize("missing", "usage.read").is_err());
}

#[tokio::test]
async fn existing_empty_registry_does_not_reinstall_removed_pomodoro() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    host.seed_bundle("pomodoro", &package("pomodoro"), false, true)
        .await
        .unwrap();
    assert!(host.list().is_empty());
}

#[test]
fn reports_exclude_conversation_content_and_unknown_internal_fields() {
    let visible = display_report(
        json!({"report":{"generatedAt":"today","usage":[],"sessions":[{"title":"private","path":"/private"}],"turns":[{"message":"private"}],"secret":"do not expose"},"currentQuotas":{},"menuBarQuotaOptions":{},"credential":"do not expose"}),
    );
    assert_eq!(visible["report"]["sessions"], json!([]));
    assert_eq!(visible["report"]["turns"], json!([]));
    assert!(visible.get("credential").is_none());
    assert!(visible["report"].get("secret").is_none());
    assert_eq!(visible["report"]["generatedAt"], "today");
    assert_eq!(permission("usage.history"), Some("usage.read"));
    assert_eq!(permission("usage.annual"), Some("usage.read"));
    assert_eq!(permission("usage.lan-peers"), Some("usage.read"));
    assert_eq!(permission("usage.lan-peer-test"), Some("usage.read"));
    assert_eq!(permission("usage.lan-peer-save"), Some("usage.settings"));
    assert_eq!(permission("usage.lan-peer-remove"), Some("usage.settings"));
    assert_eq!(permission("usage.export"), Some("usage.export"));
    assert_eq!(permission("usage.export-image"), Some("usage.export"));
    assert_eq!(permission("usage.dashboard"), Some("usage.settings"));
    assert_eq!(permission("calendar.events"), Some("calendar.read"));
    assert_eq!(permission("system.memory"), Some("system.read"));
    assert_eq!(
        permission("notifications.status"),
        Some("notifications.read")
    );
    assert_eq!(permission("notifications.send"), Some("notifications.send"));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.8.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.7.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.6.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.5.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.4.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.3.0"
    ));
    assert!(zyglance_plugin_sdk::satisfies(
        zyglance_plugin_sdk::API_VERSION,
        "^1.2.0"
    ));
    assert!(!zyglance_plugin_sdk::satisfies("1.7.0", "^1.8.0"));
    assert!(!zyglance_plugin_sdk::satisfies("1.6.0", "^1.7.0"));
    assert!(!zyglance_plugin_sdk::satisfies("1.5.0", "^1.6.0"));
    assert!(!zyglance_plugin_sdk::satisfies("1.4.0", "^1.5.0"));
    assert!(!zyglance_plugin_sdk::satisfies("1.2.0", "^1.3.0"));
    assert!(!zyglance_plugin_sdk::satisfies("1.1.0", "^1.2.0"));
    assert_eq!(permission("status"), None);
    assert_eq!(permission("arbitrary.invoke"), None);
    assert_eq!(event_permission("report"), Some("usage.read"));
    assert_eq!(
        event_permission("plugins-changed"),
        Some("preferences.read")
    );
    assert_eq!(
        event_permission("notifications-status"),
        Some("notifications.read")
    );
    assert_eq!(event_permission("private-event"), None);
}

#[test]
fn quota_fetch_write_uses_existing_usage_permission() {
    assert_eq!(
        quotanest_desktop::plugin_capabilities::permission("usage.quota-fetch"),
        Some("usage.settings")
    );
}

#[tokio::test]
async fn bundled_skill_usage_package_validates_and_respects_disable_or_uninstall_on_restart() {
    // 1. 校验真实构建出的 skill-usage.qn 清单、权限、贡献点与完整性哈希
    let real_bytes = std::fs::read(package("skill-usage"))
        .expect("先执行 pnpm --dir apps/desktop build 构建内置插件包");
    let real_pkg = zyglance_plugin_sdk::package::Package::read(
        &real_bytes,
        &quotanest_desktop::platform::plugin_platform(),
    )
    .unwrap();
    assert_eq!(real_pkg.manifest.id, "skill-usage");
    assert_eq!(real_pkg.manifest.api_version, "^1.6.0");
    let backend = format!("bin/quotanest-skill-usage{}", std::env::consts::EXE_SUFFIX);
    assert_eq!(real_pkg.manifest.backend.as_deref(), Some(backend.as_str()));
    assert_eq!(
        real_pkg.manifest.permissions,
        vec!["storage".to_string(), "background".to_string()]
    );
    assert_eq!(real_pkg.manifest.contributions.len(), 2);

    // 2. 用无后台变体验证 seed_bundle 的首次引入、停用保留与卸载不回装契约（不触发扫描本机真实 HOME）
    let dir = tempfile::tempdir().unwrap();
    let ui_only_pkg = dir.path().join("skill-usage-ui-only.qn");
    let script = r#"
import hashlib, json, sys, zipfile
src, dst = sys.argv[1:]
with zipfile.ZipFile(src) as z:
    files = {n: z.read(n) for n in z.namelist()}
manifest = json.loads(files.pop('plugin.json'))
backend = manifest.get('backend')
if backend:
    files.pop(backend, None)
manifest['backend'] = None
manifest['files'] = {n: hashlib.sha256(b).hexdigest() for n, b in files.items()}
files['plugin.json'] = json.dumps(manifest).encode()
with zipfile.ZipFile(dst, 'w', compression=zipfile.ZIP_STORED) as z:
    for n, b in files.items():
        info = zipfile.ZipInfo(n)
        info.create_system = 3
        info.external_attr = 0o100600 << 16
        z.writestr(info, b)
"#;
    assert!(
        std::process::Command::new("node")
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../tools/run-python.mjs"
            ))
            .args(["-c", script])
            .arg(package("skill-usage"))
            .arg(&ui_only_pkg)
            .status()
            .unwrap()
            .success()
    );

    let mut host = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    host.seed_bundle("skill-usage", &ui_only_pkg, false, false)
        .await
        .unwrap();
    let info = host
        .list()
        .into_iter()
        .find(|p| p.manifest.id == "skill-usage")
        .unwrap();
    // 默认关闭，手动启用后正常运行
    assert!(!info.enabled && info.error.is_none());
    host.set_enabled("skill-usage", true).await.unwrap();
    let enabled_info = host
        .list()
        .into_iter()
        .find(|p| p.manifest.id == "skill-usage")
        .unwrap();
    assert!(enabled_info.enabled && enabled_info.running && enabled_info.error.is_none());

    // 停用后重启保持停用。
    host.set_enabled("skill-usage", false).await.unwrap();
    drop(host);

    let mut after_disable = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    after_disable
        .seed_bundle("skill-usage", &ui_only_pkg, false, false)
        .await
        .unwrap();
    let disabled_info = after_disable
        .list()
        .into_iter()
        .find(|p| p.manifest.id == "skill-usage")
        .unwrap();
    assert!(!disabled_info.enabled);

    // 卸载后重启不强制恢复。
    after_disable.uninstall("skill-usage").await.unwrap();
    drop(after_disable);

    let mut after_uninstall = Host::open(
        dir.path().into(),
        quotanest_desktop::platform::plugin_platform(),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    after_uninstall
        .seed_bundle("skill-usage", &ui_only_pkg, false, false)
        .await
        .unwrap();
    assert!(
        !after_uninstall
            .list()
            .iter()
            .any(|p| p.manifest.id == "skill-usage")
    );
}
