//! 平台路径约定的用例。
//!
//! 三套路径在任何机器上都能构造，所以三套都真的测到了——macOS 上也验 Windows 的那一套。

use std::collections::BTreeMap;

use quotanest_collector::platform::{HostPaths, HostPlatform, PathFlavor, process_environment};
use quotanest_core::ports::{Platform, PlatformPaths};

/// 造一张环境变量表。
fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// 断言用：把 `&[String]` 比成 `&[&str]`。
fn as_strs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

// ============================================================ macOS

#[test]
fn macos_home_取自_home() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(paths.home(), "/Users/alice");
}

#[test]
fn macos_home_缺失时构造失败() {
    // 端口没有 `Result` 可还，所以缺 HOME 时在构造期就失败——
    // 早失败好过后面拼出奇怪路径。
    let error = HostPaths::new(PathFlavor::MacOs, &env(&[])).expect_err("HOME 缺失应当构造失败");
    assert_eq!(error.summary, "NoHomeDirectory");
}

#[test]
fn macos_app_data_是_home_下的_quotanest() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(paths.app_data(), "/Users/alice/.quotanest");
}

#[test]
fn macos_application_directories_是_applications_与_home_applications() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(
        as_strs(paths.application_directories()),
        ["/Applications", "/Users/alice/Applications"]
    );
}

#[test]
fn macos_搜索路径_常见目录在前_path_拆开在后() {
    let paths = HostPaths::new(
        PathFlavor::MacOs,
        &env(&[("HOME", "/Users/alice"), ("PATH", "/usr/bin:/bin")]),
    )
    .expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/Users/alice/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/alice/.bun/bin",
            "/usr/bin",
            "/bin",
        ]
    );
}

#[test]
fn macos_搜索路径_去重保序() {
    // PATH 里混进一个已经在常见目录里的路径，结果里只应出现一次，
    // 且位置是常见目录第一次出现的位置。
    let paths = HostPaths::new(
        PathFlavor::MacOs,
        &env(&[
            ("HOME", "/Users/alice"),
            ("PATH", "/usr/local/bin:/usr/bin"),
        ]),
    )
    .expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/Users/alice/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/alice/.bun/bin",
            "/usr/bin",
        ]
    );
}

#[test]
fn macos_path_缺失时只有常见目录() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/Users/alice/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/Users/alice/.bun/bin",
        ]
    );
}

#[test]
fn macos_可执行文件扩展名只有空串() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(as_strs(paths.executable_extensions()), [""]);
}

#[test]
fn macos_join_用斜杠拼接() {
    let paths =
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/Users/alice")])).expect("HOME 已给");
    assert_eq!(paths.join(&["a", "b", "c"]), "a/b/c");
}

// ============================================================ Linux

#[test]
fn linux_home_取自_home() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert_eq!(paths.home(), "/home/alice");
}

#[test]
fn linux_home_缺失时构造失败() {
    let error = HostPaths::new(PathFlavor::Linux, &env(&[])).expect_err("HOME 缺失应当构造失败");
    assert_eq!(error.summary, "NoHomeDirectory");
}

#[test]
fn linux_app_data_是_home_下的_quotanest() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert_eq!(paths.app_data(), "/home/alice/.quotanest");
}

#[test]
fn linux_application_directories_为空() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert!(paths.application_directories().is_empty());
}

#[test]
fn linux_搜索路径_常见目录在前_无_homebrew() {
    let paths = HostPaths::new(
        PathFlavor::Linux,
        &env(&[("HOME", "/home/alice"), ("PATH", "/usr/bin:/bin")]),
    )
    .expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/home/alice/.local/bin",
            "/usr/local/bin",
            "/home/alice/.bun/bin",
            "/usr/bin",
            "/bin",
        ]
    );
}

#[test]
fn linux_搜索路径_去重保序() {
    let paths = HostPaths::new(
        PathFlavor::Linux,
        &env(&[("HOME", "/home/alice"), ("PATH", "/usr/local/bin:/usr/bin")]),
    )
    .expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/home/alice/.local/bin",
            "/usr/local/bin",
            "/home/alice/.bun/bin",
            "/usr/bin",
        ]
    );
}

#[test]
fn linux_path_缺失时只有常见目录() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            "/home/alice/.local/bin",
            "/usr/local/bin",
            "/home/alice/.bun/bin",
        ]
    );
}

#[test]
fn linux_可执行文件扩展名只有空串() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert_eq!(as_strs(paths.executable_extensions()), [""]);
}

#[test]
fn linux_join_用斜杠拼接() {
    let paths =
        HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/home/alice")])).expect("HOME 已给");
    assert_eq!(paths.join(&["a", "b", "c"]), "a/b/c");
}

// ============================================================ Windows

#[test]
fn windows_home_取自_userprofile() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(paths.home(), r"C:\Users\alice");
}

#[test]
fn windows_userprofile_缺失时构造失败() {
    let error =
        HostPaths::new(PathFlavor::Windows, &env(&[])).expect_err("USERPROFILE 缺失应当构造失败");
    assert_eq!(error.summary, "NoHomeDirectory");
}

#[test]
fn windows_app_data_优先取_appdata() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[
            ("USERPROFILE", r"C:\Users\alice"),
            ("APPDATA", r"C:\Users\alice\AppData\Roaming"),
        ]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        paths.app_data(),
        r"C:\Users\alice\AppData\Roaming\quotanest"
    );
}

#[test]
fn windows_appdata_缺失时回退到_userprofile_下的_roaming() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        paths.app_data(),
        r"C:\Users\alice\AppData\Roaming\quotanest"
    );
}

#[test]
fn windows_application_directories_为空() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert!(paths.application_directories().is_empty());
}

#[test]
fn windows_搜索路径_含_npm_path_按分号拆开() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[
            ("USERPROFILE", r"C:\Users\alice"),
            ("APPDATA", r"C:\Users\alice\AppData\Roaming"),
            ("PATH", r"C:\Windows;C:\Windows\System32"),
        ]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [
            r"C:\Users\alice\.local\bin",
            r"C:\Users\alice\AppData\Roaming\npm",
            r"C:\Windows",
            r"C:\Windows\System32",
        ]
    );
}

#[test]
fn windows_appdata_缺失时省略_npm_目录() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice"), ("PATH", r"C:\Windows")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [r"C:\Users\alice\.local\bin", r"C:\Windows"]
    );
}

#[test]
fn windows_搜索路径_去重保序() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[
            ("USERPROFILE", r"C:\Users\alice"),
            ("PATH", r"C:\Users\alice\.local\bin;C:\Windows"),
        ]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [r"C:\Users\alice\.local\bin", r"C:\Windows"]
    );
}

#[test]
fn windows_path_缺失时只有常见目录() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        as_strs(paths.executable_search_path()),
        [r"C:\Users\alice\.local\bin"]
    );
}

#[test]
fn windows_可执行文件扩展名顺序是_exe_cmd_bat_空串() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        as_strs(paths.executable_extensions()),
        [".exe", ".cmd", ".bat", ""]
    );
}

#[test]
fn windows_join_用反斜杠拼接() {
    let paths = HostPaths::new(
        PathFlavor::Windows,
        &env(&[("USERPROFILE", r"C:\Users\alice")]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(paths.join(&["a", "b", "c"]), r"a\b\c");
}

// ============================================================ host_platform

#[test]
fn host_platform_按操作系统选择对应实现() {
    let platform = HostPlatform::host(Some(env(&[
        ("HOME", "/Users/alice"),
        ("USERPROFILE", r"C:\Users\alice"),
    ])))
    .expect("两个主目录变量都给了，哪个平台都构造得出来");
    assert_eq!(platform.flavor(), PathFlavor::host());
    // 这个仓库的开发与 CI 机器目前都是 macOS；写死条件断言，其他系统上
    // 这条用例只验「选的是本机那一套」而不误报失败。
    if cfg!(target_os = "macos") {
        assert_eq!(platform.flavor(), PathFlavor::MacOs);
        assert_eq!(platform.paths().app_data(), "/Users/alice/.quotanest");
    }
}

#[test]
fn host_platform_缺省环境取进程自己的环境变量() {
    let platform = HostPlatform::host(None).expect("测试进程一定有主目录环境变量");
    let mut inherited = process_environment();
    inherited.remove("PATH");
    let mut effective = platform.environment().clone();
    effective.remove("PATH");
    assert_eq!(effective, inherited);
}

#[test]
fn host_platform_短_path_补入常见目录并保留自定义目录() {
    let platform = HostPlatform::new(
        PathFlavor::MacOs,
        env(&[
            ("HOME", "/Users/alice"),
            ("PATH", "/usr/bin:/bin:/custom/bin:/opt/homebrew/bin"),
            ("CODEX_HOME", "/custom/codex"),
        ]),
    )
    .expect("HOME 已给");
    assert_eq!(
        platform.environment()["PATH"],
        "/Users/alice/.local/bin:/opt/homebrew/bin:/usr/local/bin:/Users/alice/.bun/bin:/usr/bin:/bin:/custom/bin"
    );
    assert_eq!(platform.environment()["CODEX_HOME"], "/custom/codex");
}

#[test]
fn host_platform_windows_子进程_path_用分号且保留系统目录() {
    let platform = HostPlatform::new(
        PathFlavor::Windows,
        env(&[
            ("USERPROFILE", r"C:\Users\alice"),
            ("APPDATA", r"C:\Users\alice\AppData\Roaming"),
            ("PATH", r"C:\Windows\System32;C:\tools\node"),
        ]),
    )
    .expect("USERPROFILE 已给");
    assert_eq!(
        platform.environment()["PATH"],
        r"C:\Users\alice\.local\bin;C:\Users\alice\AppData\Roaming\npm;C:\Windows\System32;C:\tools\node"
    );
}

// ============================================================== join 的三条规则
//
// join 是自己实现的，所以这三条通行的路径拼接语义必须自己钉住。

#[test]
fn join_跳过空片段() {
    assert_eq!(
        HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/h")]))
            .expect("HOME 已给")
            .join(&["a", "", "b"]),
        "a/b"
    );
}

#[test]
fn join_遇到绝对路径片段就重新开始() {
    let posix = HostPaths::new(PathFlavor::Linux, &env(&[("HOME", "/h")])).expect("HOME 已给");
    assert_eq!(posix.join(&["a", "/b", "c"]), "/b/c");

    let windows = HostPaths::new(PathFlavor::Windows, &env(&[("USERPROFILE", r"C:\h")]))
        .expect("USERPROFILE 已给");
    // 盘符根与当前盘根都算绝对路径。
    assert_eq!(windows.join(&[r"C:\a", r"D:\b"]), r"D:\b");
    assert_eq!(windows.join(&["a", r"\b"]), r"\b");
}

#[test]
fn join_已经以分隔符结尾时不补分隔符() {
    let posix = HostPaths::new(PathFlavor::MacOs, &env(&[("HOME", "/h")])).expect("HOME 已给");
    assert_eq!(posix.join(&["a/", "b"]), "a/b");

    let windows = HostPaths::new(PathFlavor::Windows, &env(&[("USERPROFILE", r"C:\h")]))
        .expect("USERPROFILE 已给");
    // windows context 里 `/` 也是分隔符，所以这里不会拼成 `a/\b`。
    assert_eq!(windows.join(&["a/", "b"]), "a/b");
    assert_eq!(
        windows.join(&[r"C:\Users\alice\", "x"]),
        r"C:\Users\alice\x"
    );
}
