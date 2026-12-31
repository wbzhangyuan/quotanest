use quotanest_desktop::diagnostics::{CheckState::*, command_check, log_check, quota_check};
use quotanest_protocol::models::UsageReport;

#[test]
fn 区分可选客户端和已安装但缺失日志目录() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("absent").display().to_string();
    assert_eq!(
        log_check("Codex", "codex", vec![dir.clone()], false).state,
        Optional
    );
    assert_eq!(
        log_check("Codex", "codex", vec![dir], true).state,
        Attention
    );
    assert_eq!(command_check("Codex", None, true).state, Attention);
    assert_eq!(command_check("Codex", None, false).state, Disabled);
}

#[test]
fn 只抽查对应来源的非空会话并且不泄露路径() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("private-name");
    std::fs::create_dir(&dir).unwrap();
    let check = || log_check("Codex", "codex", vec![dir.display().to_string()], true);
    std::fs::write(dir.join("other.jsonl"), "irrelevant").unwrap();
    let file = dir.join("rollout-example.jsonl");
    std::fs::write(&file, "").unwrap();
    assert_eq!(check().state, Pending);
    std::fs::write(&file, "secret-content").unwrap();
    let row = check();
    assert_eq!(row.state, Ready);
    assert!(!row.detail.contains("private-name") && !row.detail.contains("secret-content"));
    assert_eq!(
        log_check("Codex", "codex", vec![file.display().to_string()], true).state,
        Attention
    );
}

#[test]
fn 额度失败与未采集关闭三种状态分开且不输出原始错误() {
    let mut report = UsageReport::empty(chrono::Utc::now());
    assert_eq!(quota_check("Codex", "codex", None, true).state, Pending);
    assert_eq!(
        quota_check("Codex", "codex", Some(&report), true).state,
        Pending
    );
    report
        .notices
        .insert("codex".into(), "未登录（private-name）".into());
    let row = quota_check("Codex", "codex", Some(&report), true);
    assert_eq!(row.state, Attention);
    assert!(row.detail.contains("登录") && !row.detail.contains("private-name"));
    report.notices.insert(
        "codex".into(),
        "额度读取失败（error sending request for url private-url）".into(),
    );
    let row = quota_check("Codex", "codex", Some(&report), true);
    assert!(row.detail.contains("网络") && !row.detail.contains("private-url"));
    assert_eq!(
        quota_check("Codex", "codex", Some(&report), false).state,
        Disabled
    );
}
