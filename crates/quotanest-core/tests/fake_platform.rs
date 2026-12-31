//! [`FakePlatform`] 与 [`ScriptedProcess`] 的用例：路径、环境、文件读写、目录列举、
//! 目录监听、子进程脚本。
//!
//! 两条要覆盖的退路：`watch()` 可以被配置成失败（端口把「订阅建立不起来」表达成
//! `Err`，Scheduler 有一条「盯不上也不致命」的分支要验），以及 `on_stdin`
//! 回一行到标准输出（「收到请求才回一行」的引擎就是这个形状）。

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::ports::{Platform, PortError, RunningProcess};
use quotanest_core::testing::{FakePlatform, ScriptedProcess};

fn utc(year: i32, month: u32, day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

// ------------------------------------------------- FakePlatform file system

/// exists and readAsString reflect constructor files。
#[tokio::test]
async fn exists_and_read_as_string_reflect_constructor_files() {
    let platform = FakePlatform::builder().file("/data/a.txt", "hello").build();

    assert!(platform.fs().exists("/data/a.txt").await);
    assert!(!platform.fs().exists("/data/missing.txt").await);
    assert_eq!(
        platform.fs().read_as_string("/data/a.txt").await.unwrap(),
        "hello"
    );
}

/// writeAsString adds a file that can then be read back。
#[tokio::test]
async fn write_as_string_adds_a_file_that_can_then_be_read_back() {
    let platform = FakePlatform::new();

    platform
        .fs()
        .write_as_string("/data/new.txt", "content")
        .await
        .unwrap();

    assert_eq!(
        platform.fs().read_as_string("/data/new.txt").await.unwrap(),
        "content"
    );
    assert!(platform.fs().exists("/data/new.txt").await);
}

/// stat reports file size and isDirectory false for a file。
#[tokio::test]
async fn stat_reports_file_size_and_is_directory_false_for_a_file() {
    let platform = FakePlatform::builder().file("/data/a.txt", "hello").build();

    let info = platform.fs().stat("/data/a.txt").await;

    let info = info.expect("文件存在就该有 stat");
    assert!(!info.is_directory);
    assert_eq!(info.size, 5);
}

/// stat reports isDirectory true for a known directory。
#[tokio::test]
async fn stat_reports_is_directory_true_for_a_known_directory() {
    let platform = FakePlatform::builder().directory("/data").build();

    let info = platform.fs().stat("/data").await;

    assert!(info.expect("目录存在就该有 stat").is_directory);
}

/// stat returns null for a path that does not exist。
#[tokio::test]
async fn stat_returns_none_for_a_path_that_does_not_exist() {
    let platform = FakePlatform::new();
    assert!(platform.fs().stat("/nowhere").await.is_none());
}

/// list non-recursive returns only direct child files。
#[tokio::test]
async fn list_non_recursive_returns_only_direct_child_files() {
    let platform = FakePlatform::builder()
        .file("/data/a.txt", "a")
        .file("/data/b.txt", "b")
        .file("/data/sub/c.txt", "c")
        .build();

    let files = platform.fs().list("/data", false).await.unwrap();

    assert_eq!(files, vec!["/data/a.txt", "/data/b.txt"]);
}

/// list recursive returns files at every depth。
#[tokio::test]
async fn list_recursive_returns_files_at_every_depth() {
    let platform = FakePlatform::builder()
        .file("/data/a.txt", "a")
        .file("/data/sub/c.txt", "c")
        .build();

    let files = platform.fs().list("/data", true).await.unwrap();

    assert_eq!(files, vec!["/data/a.txt", "/data/sub/c.txt"]);
}

/// readBytes honors the start offset。
#[tokio::test]
async fn read_bytes_honors_the_start_offset() {
    let platform = FakePlatform::builder().file("/log.jsonl", "abcdef").build();

    let bytes = platform.fs().read_bytes("/log.jsonl", 3).await.unwrap();

    assert_eq!(String::from_utf8(bytes).unwrap(), "def");
}

/// readBytes with start 0 returns the whole file。
#[tokio::test]
async fn read_bytes_with_start_zero_returns_the_whole_file() {
    let platform = FakePlatform::builder().file("/log.jsonl", "abcdef").build();

    let bytes = platform.fs().read_bytes("/log.jsonl", 0).await.unwrap();

    assert_eq!(String::from_utf8(bytes).unwrap(), "abcdef");
}

/// readBytes with start past the end of the file returns an empty list。
#[tokio::test]
async fn read_bytes_with_start_past_the_end_returns_empty() {
    let platform = FakePlatform::builder().file("/log.jsonl", "abcdef").build();

    let bytes = platform.fs().read_bytes("/log.jsonl", 999).await.unwrap();

    assert!(bytes.is_empty());
}

/// list does not treat a sibling directory sharing a prefix as a child。
#[tokio::test]
async fn list_does_not_treat_a_sibling_directory_sharing_a_prefix_as_a_child() {
    let platform = FakePlatform::builder()
        .file("/a/b/x.txt", "x")
        .file("/a/bc/y.txt", "y")
        .build();

    let files = platform.fs().list("/a/b", true).await.unwrap();

    assert_eq!(files, vec!["/a/b/x.txt"]);
}

/// list_directories returns only direct child directories and rejects missing roots。
#[tokio::test]
async fn list_directories_returns_only_direct_children() {
    let platform = FakePlatform::builder()
        .file("/root/top.txt", "x")
        .file("/root/a/deep/file.txt", "y")
        .directory("/root/b")
        .directory("/root-other/c")
        .build();

    let dirs = platform.fs().list_directories("/root").await.unwrap();
    assert_eq!(dirs, vec!["/root/a", "/root/b"]);
    assert_eq!(
        platform.fs().list_directories("/nowhere").await,
        Err(PortError::new("NoSuchDirectory"))
    );
}

/// list throws StateError for a directory that does not exist。
/// 失败是 `Err(PortError)`，摘要只有类型名级别，塞不进路径。
#[tokio::test]
async fn list_errors_for_a_directory_that_does_not_exist() {
    let platform = FakePlatform::new();
    assert_eq!(
        platform.fs().list("/nowhere", false).await,
        Err(PortError::new("NoSuchDirectory"))
    );
}

/// constructor files and directories register exists() for every ancestor directory。
#[tokio::test]
async fn constructor_files_register_exists_for_every_ancestor_directory() {
    let platform = FakePlatform::builder()
        .file("/home/test/.claude/projects/a.jsonl", "x")
        .build();

    assert!(platform.fs().exists("/home/test/.claude/projects").await);
    assert!(platform.fs().exists("/home/test/.claude").await);
    assert!(platform.fs().exists("/home/test").await);
    assert!(platform.fs().exists("/home").await);
    assert!(platform.fs().exists("/").await);
}

/// writeAsString registers exists() for every ancestor directory of the written path。
#[tokio::test]
async fn write_as_string_registers_exists_for_every_ancestor_directory() {
    let platform = FakePlatform::new();

    platform
        .fs()
        .write_as_string("/deep/nested/dir/file.txt", "x")
        .await
        .unwrap();

    assert!(platform.fs().exists("/deep/nested/dir").await);
    assert!(platform.fs().exists("/deep/nested").await);
    assert!(platform.fs().exists("/deep").await);
}

/// a directory given directly to the constructor also registers its ancestors。
#[tokio::test]
async fn a_directory_given_directly_also_registers_its_ancestors() {
    let platform = FakePlatform::builder().directory("/a/b/c").build();

    assert!(platform.fs().exists("/a/b").await);
    assert!(platform.fs().exists("/a").await);
}

/// watch delivers emitChange for paths under the watched directory。
/// mpsc 是同步入队的，直接 `try_recv` 即可，不需要放行事件队列。
#[tokio::test]
async fn watch_delivers_emit_change_for_paths_under_the_watched_directory() {
    let platform = FakePlatform::new();
    let mut changes = platform.fs().watch("/data").unwrap();

    platform.emit_change("/data/a.txt");
    platform.emit_change("/other/b.txt");

    assert_eq!(changes.try_recv().ok(), Some("/data/a.txt".to_string()));
    assert!(changes.try_recv().is_err(), "别的目录的变化不该送过来");
    // 把接收端丢掉就是退订。
    drop(changes);
}

/// close() closes every outstanding watch stream and clears them。
/// Rust 里「关流」就是把发送端丢掉，接收端随即收到 `None`。
#[tokio::test]
async fn close_closes_every_outstanding_watch_stream_and_clears_them() {
    let platform = FakePlatform::new();
    let mut changes = platform.fs().watch("/data").unwrap();

    platform.close();

    assert_eq!(changes.recv().await, None);
    // 没有任何监听时再 close() 一次应当是空操作。
    platform.close();
}

/// 端口允许 `watch()` 失败（目录不存在、平台不支持）。
/// Scheduler 要验证「盯不上目录不致命，兜底定时器照样读」，所以假平台要能造出失败。
#[tokio::test]
async fn watch_can_be_made_to_fail() {
    let platform = FakePlatform::new();
    platform.set_watch_error(Some(PortError::new("WatchUnsupported")));

    assert_eq!(
        platform.fs().watch("/data").err(),
        Some(PortError::new("WatchUnsupported"))
    );

    platform.set_watch_error(None);
    assert!(platform.fs().watch("/data").is_ok());
}

// ------------------------------------------------------ FakePlatform clock

/// defaults to 2026-01-01 UTC and stamps constructor files with it。
#[tokio::test]
async fn defaults_to_2026_01_01_utc_and_stamps_constructor_files_with_it() {
    let platform = FakePlatform::builder().file("/a.txt", "x").build();

    assert_eq!(platform.now(), utc(2026, 1, 1));
    let info = platform.fs().stat("/a.txt").await.unwrap();
    assert_eq!(info.modified, utc(2026, 1, 1));
}

/// writeAsString stamps the mtime with the current now, not wall-clock time。
#[tokio::test]
async fn write_as_string_stamps_the_mtime_with_the_current_now() {
    let platform = FakePlatform::new();
    platform.set_now(utc(2030, 5, 1));

    platform.fs().write_as_string("/b.txt", "x").await.unwrap();

    let info = platform.fs().stat("/b.txt").await.unwrap();
    assert_eq!(info.modified, utc(2030, 5, 1));
}

/// setModified overrides the recorded mtime for a specific file。
#[tokio::test]
async fn set_modified_overrides_the_recorded_mtime_for_a_specific_file() {
    let platform = FakePlatform::builder().file("/a.txt", "x").build();
    let at = utc(2027, 3, 4);

    platform.set_modified("/a.txt", at);

    let info = platform.fs().stat("/a.txt").await.unwrap();
    assert_eq!(info.modified, at);
}

// -------------------------------------------------------- FakePlatform processes

/// start throws StateError for an unscripted executable。
#[tokio::test]
async fn start_errors_for_an_unscripted_executable() {
    let platform = FakePlatform::new();
    assert_eq!(
        platform
            .processes()
            .start("missing", &[], None, None)
            .await
            .err(),
        Some(PortError::new("NoScriptedExecutable"))
    );
}

/// start returns the scripted process and records it。
/// 同一性用 `Arc::ptr_eq` 比。
#[tokio::test]
async fn start_returns_the_scripted_process_and_records_it() {
    let process = ScriptedProcess::builder().exit_code(0).build();
    let platform = FakePlatform::builder()
        .fixed_script("echo", process.clone())
        .build();

    let started = platform
        .processes()
        .start("echo", &["hi".to_string()], None, None)
        .await
        .unwrap();

    assert!(Arc::ptr_eq(
        &started,
        &(process.clone() as Arc<dyn RunningProcess>)
    ));
    let recorded = platform.started();
    assert_eq!(recorded.len(), 1);
    assert!(Arc::ptr_eq(&recorded[0], &process));
}

/// onStdin reacts to writeLine。
/// Rust 的回调改成「返回要往标准输出回的行」，这里只断言输入被记下并被看到。
#[tokio::test]
async fn on_stdin_reacts_to_write_line() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let recorder = seen.clone();
    let process = ScriptedProcess::builder()
        .on_stdin(Arc::new(move |line: &str| {
            recorder.lock().unwrap().push(line.to_string());
            Vec::new()
        }))
        .build();

    process.write_line("get_usage").unwrap();

    assert_eq!(process.stdin_lines(), vec!["get_usage".to_string()]);
    assert_eq!(*seen.lock().unwrap(), vec!["get_usage".to_string()]);
}

/// 补充：Rust 的 `on_stdin` 返回值直接进标准输出，模拟「收到请求才回一行」的引擎。
#[tokio::test]
async fn on_stdin_can_answer_on_stdout() {
    let process = ScriptedProcess::builder()
        .on_stdin(Arc::new(|line: &str| vec![format!("ack:{line}")]))
        .build();
    let mut stdout = process.take_stdout_lines().expect("首次取走标准输出");

    process.write_line("get_usage").unwrap();

    assert_eq!(stdout.recv().await, Some("ack:get_usage".to_string()));
    assert!(
        process.take_stdout_lines().is_none(),
        "标准输出只能取走一次"
    );
}

/// kill completes exitCode with -1。
#[tokio::test]
async fn kill_completes_exit_code_with_minus_one() {
    let process = ScriptedProcess::new();

    process.kill().await.unwrap();

    assert_eq!(process.exit_code().await, -1);
}

/// kill after a natural exit does not override the exit code。
#[tokio::test]
async fn kill_after_a_natural_exit_does_not_override_the_exit_code() {
    let process = ScriptedProcess::builder().exit_code(0).build();

    assert_eq!(process.exit_code().await, 0);
    process.kill().await.unwrap();

    assert_eq!(process.exit_code().await, 0);
}

/// start fills in arguments, workingDirectory and environment on the scripted process。
#[tokio::test]
async fn start_fills_in_arguments_working_directory_and_environment() {
    let process = ScriptedProcess::new();
    let platform = FakePlatform::builder()
        .fixed_script("claude", process.clone())
        .build();
    let environment = BTreeMap::from([("CODEX_HOME".to_string(), "/x".to_string())]);

    platform
        .processes()
        .start(
            "claude",
            &["--usage".to_string()],
            Some("/home/test"),
            Some(&environment),
        )
        .await
        .unwrap();

    assert_eq!(process.arguments(), Some(vec!["--usage".to_string()]));
    assert_eq!(process.working_directory(), Some("/home/test".to_string()));
    assert_eq!(process.environment(), Some(environment));
}
