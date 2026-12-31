use std::path::{Path, PathBuf};
use zyglance_plugin_sdk::package::Package;
fn source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/plugin-packages/pomodoro.qn")
}
fn rewrite(root: &Path, mutation: &str) -> Vec<u8> {
    let output = root.join("mutated.qn");
    let script = r#"
import json,sys,zipfile
source,out,mutation=sys.argv[1:]
with zipfile.ZipFile(source) as z: files={n:z.read(n) for n in z.namelist()}
manifest=json.loads(files['plugin.json'])
if mutation=='api': manifest['apiVersion']='^2.0.0'
if mutation=='permission': manifest['permissions'].append('filesystem-anywhere')
if mutation=='missing': files.pop(manifest['ui'])
if mutation=='hash': files[manifest['ui']]+=b'corrupted'
if mutation=='extra': files['unexpected.txt']=b'undeclared'
if mutation=='path': files['../escape']=b'escape'
files['plugin.json']=json.dumps(manifest).encode()
with zipfile.ZipFile(out,'w',compression=zipfile.ZIP_STORED) as z:
 for n,b in files.items():
  info=zipfile.ZipInfo(n);info.create_system=3;info.external_attr=(0o120700 if mutation=='symlink' and n==manifest['ui'] else 0o100700)<<16
  info.compress_type=zipfile.ZIP_DEFLATED if mutation=='compressed' else zipfile.ZIP_STORED
  z.writestr(info,b)
 if mutation=='duplicate': z.writestr('plugin.json',files['plugin.json'])
"#;
    let mut python = if cfg!(windows) {
        let mut command = std::process::Command::new("py");
        command.arg("-3");
        command
    } else {
        std::process::Command::new("python3")
    };
    assert!(
        python
            .args(["-c", script])
            .arg(source())
            .arg(&output)
            .arg(mutation)
            .status()
            .unwrap()
            .success()
    );
    std::fs::read(output).unwrap()
}
fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}
#[test]
fn real_package_has_verified_entries_and_platform_contract() {
    let bytes = std::fs::read(source()).expect("先构建番茄钟插件包");
    let package = Package::read(&bytes, &platform()).unwrap();
    assert_eq!(package.manifest.id, "pomodoro");
    assert_eq!(package.manifest.contributions.len(), 3);
    assert!(Package::read(&bytes, "unsupported-platform").is_err());
    for length in [0, 10, bytes.len() - 1] {
        assert!(Package::read(&bytes[..length], &platform()).is_err());
    }
}
#[test]
fn package_file_names_only_accept_qn_case_insensitively() {
    use zyglance_plugin_sdk::package::validate_package_name;
    for name in ["pomodoro.qn", "番茄钟.QN", "plugin.Qn"] {
        assert!(validate_package_name(name).is_ok());
    }
    for name in ["plugin.zip", "plugin.qn.zip", "plugin", "plugin.qn ", ""] {
        assert!(validate_package_name(name).is_err());
    }
}
#[test]
fn package_rejects_traversal_links_duplicates_unknown_files_and_bad_contracts() {
    let root = tempfile::tempdir().unwrap();
    for mutation in [
        "api",
        "permission",
        "missing",
        "hash",
        "extra",
        "path",
        "symlink",
        "compressed",
        "duplicate",
    ] {
        assert!(
            Package::read(&rewrite(root.path(), mutation), &platform()).is_err(),
            "accepted {mutation}"
        );
    }
}
