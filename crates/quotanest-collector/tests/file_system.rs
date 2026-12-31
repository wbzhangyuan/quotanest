//! 真实文件系统实现的用例。
//!
//! 全部在临时目录里跑，跑完即删。

use std::path::{Path, PathBuf};
use std::time::Duration;

use quotanest_collector::platform::IoFileSystem;
use quotanest_core::ports::PlatformFileSystem;
use tempfile::TempDir;

/// 建一个临时根目录；`TempDir` 析构时递归删掉。
fn temp_root() -> TempDir {
    TempDir::with_prefix("io-file-system-test").expect("临时目录建得出来")
}

/// 路径转成 `&str`，测试里路径都是 ASCII。
fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 在 `root` 下写一个文件并返回它的路径。
fn write_file(root: &Path, name: &str, contents: &str) -> PathBuf {
    let path = root.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("父目录建得出来");
    }
    std::fs::write(&path, contents).expect("写得进去");
    path
}

// ============================================================ exists

#[tokio::test]
async fn exists_文件存在时返回真() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "hi");
    assert!(IoFileSystem.exists(&s(&file)).await);
}

#[tokio::test]
async fn exists_不存在时返回假() {
    let root = temp_root();
    assert!(!IoFileSystem.exists(&s(&root.path().join("nope.txt"))).await);
}

// ============================================================ stat

#[tokio::test]
async fn stat_文件_大小正确_修改时间是_utc_不是目录() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "hello");

    let info = IoFileSystem.stat(&s(&file)).await.expect("文件在");

    assert_eq!(info.size, 5);
    assert!(!info.is_directory);
    // 端口约定 modified 是 UTC，由 `DateTime<Utc>` 这个类型保证；
    // 这里改为验它确实是刚写下的时刻，而不是纪元零点那种「取不到」的兜底值。
    let age = chrono::Utc::now() - info.modified;
    assert!(
        age >= chrono::TimeDelta::zero() && age < chrono::TimeDelta::minutes(5),
        "修改时间应当就在刚才，实际是 {}",
        info.modified
    );
}

#[tokio::test]
async fn stat_修改时间截到毫秒() {
    let root = temp_root();
    let file = write_file(root.path(), "mtime.txt", "hello");

    let info = IoFileSystem.stat(&s(&file)).await.expect("文件在");

    // 文件系统给的是纳秒（本机 APFS 实测 `…616563916`），而存档里存的是毫秒。
    // 不截断会导致重启后每轮全量重读，理由见 `file_system.rs` 里的
    // `truncate_to_millis`。
    let submilli = info.modified.timestamp_subsec_nanos() % 1_000_000;
    assert_eq!(
        submilli, 0,
        "修改时间应当截到毫秒，实际是 {}（亚毫秒残留 {submilli} 纳秒）",
        info.modified
    );
}

#[tokio::test]
async fn stat_修改时间经协议格式化后能原样往返() {
    let root = temp_root();
    let file = write_file(root.path(), "roundtrip.txt", "hello");

    let info = IoFileSystem.stat(&s(&file)).await.expect("文件在");

    // 这条钉的是「存进 store.json 再读回来还等于自己」——配方层用它判断文件变没变，
    // 不成立的话重启后每一轮都会认为文件变过。
    let text = quotanest_protocol::datetime::format(&info.modified);
    let back = quotanest_protocol::datetime::parse(&text).expect("自己写出来的一定解析得了");
    assert_eq!(
        back, info.modified,
        "修改时间经 datetime::format / parse 往返后变了：{text}"
    );
}

#[tokio::test]
async fn stat_目录_is_directory_为真() {
    let root = temp_root();
    let info = IoFileSystem.stat(&s(root.path())).await.expect("目录在");
    assert!(info.is_directory);
}

#[tokio::test]
async fn stat_不存在时返回_none() {
    let root = temp_root();
    assert!(
        IoFileSystem
            .stat(&s(&root.path().join("nope.txt")))
            .await
            .is_none()
    );
}

// ============================================================ read_as_string

#[tokio::test]
async fn read_as_string_按_utf8_读回写入的内容() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "你好，世界");
    assert_eq!(
        IoFileSystem
            .read_as_string(&s(&file))
            .await
            .expect("读得到"),
        "你好，世界"
    );
}

// ============================================================ read_bytes

#[tokio::test]
async fn read_bytes_从偏移读到文件末尾() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "0123456789");

    let bytes = IoFileSystem.read_bytes(&s(&file), 3).await.expect("读得到");

    assert_eq!(String::from_utf8(bytes).expect("都是 ASCII"), "3456789");
}

#[tokio::test]
async fn read_bytes_偏移超过文件长度时返回空() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "short");

    let bytes = IoFileSystem
        .read_bytes(&s(&file), 100)
        .await
        .expect("越界不报错");

    assert!(bytes.is_empty());
}

#[tokio::test]
async fn read_bytes_偏移为零时从头读到尾() {
    let root = temp_root();
    let file = write_file(root.path(), "a.txt", "全部内容");

    let bytes = IoFileSystem.read_bytes(&s(&file), 0).await.expect("读得到");

    assert_eq!(bytes, std::fs::read(&file).expect("读得到"));
}

// ============================================================ list

#[tokio::test]
async fn list_非递归只返回顶层文件_不含子目录() {
    let root = temp_root();
    let top = write_file(root.path(), "top.txt", "x");
    write_file(&root.path().join("sub"), "nested.txt", "y");

    let result = IoFileSystem
        .list(&s(root.path()), false)
        .await
        .expect("目录在");

    assert_eq!(result, vec![s(&top)]);
}

#[tokio::test]
async fn list_递归包含子目录里的文件() {
    let root = temp_root();
    let top = write_file(root.path(), "top.txt", "x");
    let nested = write_file(&root.path().join("sub"), "nested.txt", "y");

    let mut result = IoFileSystem
        .list(&s(root.path()), true)
        .await
        .expect("目录在");
    result.sort();
    let mut expected = vec![s(&top), s(&nested)];
    expected.sort();

    assert_eq!(result, expected);
}

#[tokio::test]
async fn list_目录不存在时返回错误() {
    let root = temp_root();
    let error = IoFileSystem
        .list(&s(&root.path().join("nowhere")), false)
        .await
        .expect_err("目录不在应当报错");
    assert_eq!(error.summary, "NoSuchDirectory");
}

#[tokio::test]
async fn list_directories_只返回直接子目录且缺失目录报错() {
    let root = temp_root();
    write_file(root.path(), "top.txt", "x");
    let sub_a = root.path().join("alpha");
    let sub_b = root.path().join("beta");
    std::fs::create_dir_all(sub_a.join("nested")).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();

    let mut dirs = IoFileSystem
        .list_directories(&s(root.path()))
        .await
        .expect("目录在");
    dirs.sort();
    let mut expected = vec![s(&sub_a), s(&sub_b)];
    expected.sort();
    assert_eq!(dirs, expected);

    let err = IoFileSystem
        .list_directories(&s(&root.path().join("nowhere")))
        .await
        .expect_err("目录不在应当报错");
    assert_eq!(err.summary, "NoSuchDirectory");
}

// ============================================================ write_as_string

#[tokio::test]
async fn write_as_string_自动创建多级父目录() {
    let root = temp_root();
    let file = root.path().join("a").join("b").join("c.txt");

    IoFileSystem
        .write_as_string(&s(&file), "内容")
        .await
        .expect("写得进去");

    assert_eq!(std::fs::read_to_string(&file).expect("读得到"), "内容");
}

// ============================================================ watch

#[tokio::test]
async fn watch_起监听后写文件_能在超时内收到含该路径的事件() {
    let root = temp_root();
    let watched = root.path().join("watched");
    std::fs::create_dir_all(&watched).expect("目录建得出来");

    let mut events = IoFileSystem.watch(&s(&watched)).expect("订阅得上");

    // 原生监听器首次就绪需要时间；先让监听跑起来再落盘，避免事件在监听建立前
    // 发生而被漏掉。
    tokio::time::sleep(Duration::from_millis(500)).await;

    let target = write_file(&watched, "new.txt", "hi");

    let received = tokio::time::timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("10 秒内该收到事件")
        .expect("通道不该提前关闭");

    // 收到的路径要是调用方给的那个写法，不能是 FSEvents 解析符号链接之后的
    // `/private/var/...`——调用方拿它去拼路径、做前缀比对。
    assert_eq!(received, s(&target));
}

#[tokio::test]
async fn watch_目录不存在时返回错误() {
    let root = temp_root();
    let error = IoFileSystem
        .watch(&s(&root.path().join("nowhere")))
        .expect_err("目录不在应当订阅失败");
    assert_eq!(error.summary, "WatchFailed");
}
