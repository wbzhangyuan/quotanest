//! 可执行文件定位配方的用例。
//!
//! 全部用 `FakePlatform` 回放：这一层没有真 IO，三平台的差异由平台层的 `paths` 决定，
//! 这里只验证「按什么顺序试、命中条件是什么」。

use std::cmp::Ordering;

use quotanest_collector::recipes::{compare_versions_desc, locate_executable, newest_first};
use quotanest_core::ports::Platform;
use quotanest_core::testing::FakePlatform;

// =================================================== locateExecutable

#[tokio::test]
async fn 显式候选优先于搜索路径() {
    let platform = FakePlatform::builder()
        .file("/explicit/claude", "")
        .file("/usr/local/bin/claude", "")
        .executable_search_path(["/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["claude"], &["/explicit/claude"]).await;

    assert_eq!(result.as_deref(), Some("/explicit/claude"));
}

#[tokio::test]
async fn 显式候选是目录时跳过_继续走搜索路径() {
    let platform = FakePlatform::builder()
        .file("/usr/local/bin/claude", "")
        .directory("/explicit")
        .executable_search_path(["/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["claude"], &["/explicit"]).await;

    assert_eq!(result.as_deref(), Some("/usr/local/bin/claude"));
}

#[tokio::test]
async fn 显式候选都没命中时落回搜索路径() {
    let platform = FakePlatform::builder()
        .file("/usr/local/bin/claude", "")
        .executable_search_path(["/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["claude"], &["/nowhere/claude"]).await;

    assert_eq!(result.as_deref(), Some("/usr/local/bin/claude"));
}

#[tokio::test]
async fn 搜索路径顺序决定胜者_靠前的目录先命中就返回() {
    let platform = FakePlatform::builder()
        .file("/opt/homebrew/bin/claude", "")
        .file("/usr/local/bin/claude", "")
        .executable_search_path(["/opt/homebrew/bin", "/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["claude"], &[]).await;

    assert_eq!(result.as_deref(), Some("/opt/homebrew/bin/claude"));
}

#[tokio::test]
async fn windows_风格扩展名_cmd_能被找到() {
    // FakePlatform 的 join 固定用 '/' 拼接，所以这里的「Windows 路径」只是复用
    // Windows 的扩展名列表，目录仍按 '/' 拼；分隔符风格不是这条用例要验证的点。
    let platform = FakePlatform::builder()
        .file("C:/tools/foo.cmd", "")
        .executable_search_path(["C:/tools"])
        .executable_extensions([".exe", ".cmd", ""])
        .build();

    let result = locate_executable(&platform, &["foo"], &[]).await;

    assert_eq!(result.as_deref(), Some("C:/tools/foo.cmd"));
}

#[tokio::test]
async fn windows_风格扩展名_同目录有_exe_时_exe_优先() {
    let platform = FakePlatform::builder()
        .file("C:/tools/foo.cmd", "")
        .file("C:/tools/foo.exe", "")
        .executable_search_path(["C:/tools"])
        .executable_extensions([".exe", ".cmd", ""])
        .build();

    let result = locate_executable(&platform, &["foo"], &[]).await;

    assert_eq!(result.as_deref(), Some("C:/tools/foo.exe"));
}

#[tokio::test]
async fn names_有多个时先按目录再按名字() {
    // /usr/local/bin 只有 codex，/opt/homebrew/bin 只有 claude：构造成
    // 「目录优先」与「名字优先」会给出不同答案的情形。
    let platform = FakePlatform::builder()
        .file("/usr/local/bin/codex", "")
        .file("/opt/homebrew/bin/claude", "")
        .executable_search_path(["/usr/local/bin", "/opt/homebrew/bin"])
        .build();

    // 目录优先：先在 /usr/local/bin 里试 claude、codex，codex 命中即返回，
    // 不会因为 names 顺序是 ["claude", "codex"] 而去看第二个目录里的 claude。
    let result = locate_executable(&platform, &["claude", "codex"], &[]).await;

    assert_eq!(result.as_deref(), Some("/usr/local/bin/codex"));
}

#[tokio::test]
async fn 同一目录内_names_排在前面的先被尝试() {
    let platform = FakePlatform::builder()
        .file("/usr/local/bin/claude", "")
        .file("/usr/local/bin/codex", "")
        .executable_search_path(["/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["codex", "claude"], &[]).await;

    assert_eq!(result.as_deref(), Some("/usr/local/bin/codex"));
}

#[tokio::test]
async fn 都找不到时返回_none() {
    let platform = FakePlatform::builder()
        .file("/usr/local/bin/other", "")
        .executable_search_path(["/usr/local/bin"])
        .build();

    let result = locate_executable(&platform, &["claude"], &[]).await;

    assert_eq!(result, None);
}

// =================================================== compareVersionsDesc

#[test]
fn 数值段按数值比较_段数多的更新() {
    let mut names = ["1.9", "2.0.9", "1.9.0", "2.0.10"];
    names.sort_by(|a, b| compare_versions_desc(a, b));

    assert_eq!(names, ["2.0.10", "2.0.9", "1.9.0", "1.9"]);
}

#[test]
fn 非数值段按字符串比较_并且三种分隔符都切() {
    // `-` 与 `_` 也是分段符，非数值段退回字符串比较。
    assert_eq!(
        compare_versions_desc("1.9.0-beta", "1.9.0-alpha"),
        Ordering::Less
    );
    assert_eq!(compare_versions_desc("v1_10", "v1_9"), Ordering::Less);
    assert_eq!(compare_versions_desc("1.9.0", "1.9.0"), Ordering::Equal);
}

// =================================================== newestFirst

#[tokio::test]
async fn 按版本号自然序从新到旧排列目录下的文件() {
    let platform = FakePlatform::builder()
        .file("/versions/1.9.0", "")
        .file("/versions/2.0.9", "")
        .file("/versions/2.0.10", "")
        .file("/versions/1.9", "")
        .build();

    let result = newest_first(platform.fs(), "/versions").await;

    assert_eq!(
        result,
        [
            "/versions/2.0.10",
            "/versions/2.0.9",
            "/versions/1.9.0",
            "/versions/1.9",
        ]
    );
}

#[tokio::test]
async fn 目录不存在时返回空列表() {
    let platform = FakePlatform::new();

    let result = newest_first(platform.fs(), "/nowhere").await;

    assert!(result.is_empty());
}

#[tokio::test]
async fn 排序只看路径最后一段() {
    // 比较的是 basename，目录名里的数字不参与。
    let platform = FakePlatform::builder()
        .file("/app/99/1.9.0", "")
        .file("/app/99/2.0.0", "")
        .build();

    let result = newest_first(platform.fs(), "/app/99").await;

    assert_eq!(result, ["/app/99/2.0.0", "/app/99/1.9.0"]);
}

#[tokio::test]
async fn 不递归_只收目录下这一层() {
    // `newest_first` 用的是非递归的 list。
    let platform = FakePlatform::builder()
        .file("/versions/1.0.0", "")
        .file("/versions/nested/9.9.9", "")
        .build();

    let result = newest_first(platform.fs(), "/versions").await;

    assert_eq!(result, ["/versions/1.0.0"]);
}
