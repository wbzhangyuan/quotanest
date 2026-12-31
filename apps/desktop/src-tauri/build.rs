//! Tauri 的构建期准备：读 `tauri.conf.json`，生成权限与上下文要用的产物。

use std::path::PathBuf;

/// 补出来的占位首页。
///
/// 只写「目录空着」这一种情况，`pnpm build` 一跑就被真产物覆盖。内容要**可见地失败**：
/// 空目录会编出一个打开只有白屏的二进制，白屏查起来毫无线索，而这一行直接说明白
/// 少跑了哪一步。
const PLACEHOLDER: &str = r#"<!doctype html>
<html lang="zh-CN">
  <head><meta charset="UTF-8" /><title>QuotaNest</title></head>
  <body style="font-family: system-ui; padding: 2rem">
    <h1>前端还没构建</h1>
    <p>这个二进制里嵌的是 <code>src-tauri/build.rs</code> 补出来的占位页。</p>
    <p>在 <code>apps/desktop</code> 下先跑 <code>pnpm install &amp;&amp; pnpm build</code>，再重新构建。</p>
  </body>
</html>
"#;

fn main() {
    build_tray_icon();
    build_native_bridge();
    // `tauri::generate_context!` 在编译期要读 `frontendDist`（`../dist`）并把前端产物
    // 嵌进二进制。那是 pnpm 的产物目录、不入库，所以只跑 cargo（没跑过 `pnpm build`）
    // 的人——`cargo test --workspace`、CI、新克隆——会因为目录不存在而整个 workspace
    // 编不过。这里补一个目录加一张占位首页：内容由 `pnpm build` 填，
    // `tauri build` 的 `beforeBuildCommand` 会保证真打包时它是满的。
    let dist = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo 一定给这个变量"))
        .join("..")
        .join("dist");
    if let Err(error) = std::fs::create_dir_all(&dist) {
        println!("cargo:warning=建不了 {}：{error}", dist.display());
    }
    // 已经有 index.html 就一个字都不动——那是 `pnpm build` 的产物，覆盖它等于把前端删了。
    let index = dist.join("index.html");
    if !index.exists()
        && let Err(error) = std::fs::write(&index, PLACEHOLDER)
    {
        println!("cargo:warning=写不了 {}：{error}", index.display());
    }

    // cargo 默认只跟踪本 crate 的源码，tauri-build 也没有对前端产物发 rerun 指令。
    // 不加这一行，「先 cargo build（嵌进占位页）→ 再 pnpm build → 再 cargo build」会判
    // Fresh 不重编，二进制里还是那张让人先跑 pnpm build 的占位页。
    println!("cargo:rerun-if-changed={}", dist.display());

    tauri_build::build();
}

/// 菜单栏仅显示 18pt，三倍像素足够；大图缩放留在构建期，避免阻塞 UI。
fn build_tray_icon() {
    let source = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("icons/tray.png");
    println!("cargo:rerun-if-changed={}", source.display());
    let target = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("tray-menu.png");
    image::open(source)
        .expect("读取托盘图标失败")
        .resize(54, 54, image::imageops::FilterType::Lanczos3)
        .save_with_format(target, image::ImageFormat::Png)
        .expect("生成菜单栏图标失败");
}

/// 只在 macOS 编译原生展示；CLI 与其它平台不需要 Swift。
fn build_native_bridge() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let source =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../macos/MenuBar.swift");
    println!("cargo:rerun-if-changed={}", source.display());
    let output = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let calendar_source = source.with_file_name("Calendar.swift");
    println!("cargo:rerun-if-changed={}", calendar_source.display());
    let notch_source = source.with_file_name("Notch.swift");
    println!("cargo:rerun-if-changed={}", notch_source.display());
    let notification_source = source.with_file_name("Notification.swift");
    println!("cargo:rerun-if-changed={}", notification_source.display());
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => panic!("不支持的 macOS 架构：{other}"),
    };
    let status = std::process::Command::new("xcrun")
        .args([
            "swiftc",
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-O",
            "-module-name",
            "QuotaNestNative",
            "-target",
            &format!("{arch}-apple-macos14.0"),
        ])
        .arg(&source)
        .arg(&calendar_source)
        .arg(&notch_source)
        .arg(&notification_source)
        .arg("-o")
        .arg(output.join("libquotanest_native.a"))
        .status()
        .expect("macOS 原生展示需要完整 Xcode 的 swiftc");
    assert!(status.success(), "Swift 原生桥接编译失败");
    let swift = std::process::Command::new("xcrun")
        .args(["--find", "swiftc"])
        .output()
        .expect("找不到 swiftc");
    let swift = PathBuf::from(String::from_utf8(swift.stdout).unwrap().trim());
    let libraries = swift.parent().unwrap().join("../lib/swift/macosx");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-search=native={}", libraries.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=quotanest_native");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=WidgetKit");
    println!("cargo:rustc-link-lib=framework=EventKit");
    println!("cargo:rustc-link-lib=framework=ServiceManagement");
    println!("cargo:rustc-link-lib=framework=UserNotifications");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
