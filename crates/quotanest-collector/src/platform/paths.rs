//! 三平台的路径约定，实现 core 的 [`PlatformPaths`] 端口。
//!
//! 三平台合成一份：三套约定的形状完全一样，差别只在几个常量与分隔符，
//! 拆成三个类型只会把 `join` 这类共用逻辑抄三遍。选哪一套由 [`PathFlavor`] 决定，
//! **它是一个普通的值**，因此 macOS 上的测试能构造出 Windows 的那一套并断言——
//! 用 `#[cfg(windows)]` 把另外两套编译掉的话，另外两套就永远没人测。
//!
//! 端口签名是 `fn home(&self) -> &str`，没有 `Result` 可还，所以整套路径在**构造期**
//! 一次算好，`HOME` / `USERPROFILE` 缺失就构造失败——早失败好过后面拼出奇怪路径。

use std::collections::BTreeMap;

use quotanest_core::ports::{PlatformPaths, PortError, PortResult};

/// 三套路径约定。除 macOS / Windows 外的类 Unix 系统（Linux、BSD 等）一律用
/// [`PathFlavor::Linux`]，因为它们的路径与安装惯例相同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathFlavor {
    /// macOS：`$HOME`、`~/.quotanest`、有 `/Applications` 应用包惯例、有 Homebrew。
    MacOs,
    /// Linux 及其他类 Unix：`$HOME`、`~/.quotanest`、没有应用包目录、没有 Homebrew。
    Linux,
    /// Windows：`%USERPROFILE%`、`%APPDATA%\quotanest`、npm 全局的 `.cmd` 包装脚本。
    Windows,
}

impl PathFlavor {
    /// 当前跑在哪个操作系统上。**整个 server 里唯一一处操作系统判断**，
    /// 别处要分平台一律经这个值。
    pub const fn host() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }

    /// 路径分隔符。
    const fn separator(self) -> char {
        match self {
            Self::Windows => '\\',
            _ => '/',
        }
    }

    /// `PATH` 环境变量里目录之间的分隔符。
    const fn search_path_separator(self) -> char {
        match self {
            Self::Windows => ';',
            _ => ':',
        }
    }

    /// 存放用户主目录的环境变量名。
    const fn home_variable(self) -> &'static str {
        match self {
            Self::Windows => "USERPROFILE",
            _ => "HOME",
        }
    }
}

/// 按平台分隔符拼接路径片段：
///
/// - 空片段跳过；
/// - 遇到绝对路径片段就**从它重新开始**，前面拼好的一概作废；
/// - 已经以分隔符结尾时不再补一个。
///
/// 这三条就是通行的路径拼接语义，本模块的测试逐条钉住它们。
pub fn join_segments(flavor: PathFlavor, segments: &[&str]) -> String {
    let mut buffer = String::new();
    for segment in segments {
        if segment.is_empty() {
            continue;
        }
        if is_absolute(flavor, segment) {
            buffer.clear();
            buffer.push_str(segment);
            continue;
        }
        if !buffer.is_empty() && !ends_with_separator(flavor, &buffer) {
            buffer.push(flavor.separator());
        }
        buffer.push_str(segment);
    }
    buffer
}

/// 片段是不是该平台意义上的绝对路径。
///
/// Windows 上「以分隔符开头」（`\foo`，当前盘的根）与「盘符加分隔符」（`C:\foo`）都算，
/// 与 `package:path` 的 windows context 一致；`C:foo` 这种盘相对路径这里不当绝对路径，
/// 本项目里也构造不出来。
fn is_absolute(flavor: PathFlavor, segment: &str) -> bool {
    match flavor {
        PathFlavor::Windows => {
            if segment.starts_with('/') || segment.starts_with('\\') {
                return true;
            }
            let bytes = segment.as_bytes();
            bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && (bytes[2] == b'\\' || bytes[2] == b'/')
        }
        _ => segment.starts_with('/'),
    }
}

/// 已经拼好的这一段是不是以分隔符结尾。Windows 上 `/` 和 `\` 都算分隔符，
/// 所以 `join(["a/", "b"])` 在 windows context 下也是 `a/b` 而不是 `a/\b`。
fn ends_with_separator(flavor: PathFlavor, buffer: &str) -> bool {
    match flavor {
        PathFlavor::Windows => buffer.ends_with('/') || buffer.ends_with('\\'),
        _ => buffer.ends_with('/'),
    }
}

/// 去重保序、丢弃空串。三个平台的 `executable_search_path` 共用这个规则。
fn dedupe_non_empty(values: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut result = Vec::with_capacity(values.len());
    for value in values {
        if value.is_empty() {
            continue;
        }
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}

/// 一套算好的路径约定。构造只收环境变量表，全是纯函数，方便测试注入。
///
/// 端口的五个访问器都返回借用，所以值在构造期一次算好存下来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPaths {
    flavor: PathFlavor,
    home: String,
    app_data: String,
    application_directories: Vec<String>,
    executable_search_path: Vec<String>,
    executable_extensions: Vec<String>,
}

impl HostPaths {
    /// 按 `flavor` 那一套约定，从 `environment` 算出全部路径。
    ///
    /// 主目录环境变量（macOS / Linux 是 `HOME`，Windows 是 `USERPROFILE`）缺失或为空时
    /// 返回 `Err`：这说明运行环境不正常，早失败好过后面拼出奇怪路径。
    pub fn new(flavor: PathFlavor, environment: &BTreeMap<String, String>) -> PortResult<Self> {
        let home = environment
            .get(flavor.home_variable())
            .filter(|value| !value.is_empty())
            .ok_or(PortError::new("NoHomeDirectory"))?
            .clone();

        let join = |segments: &[&str]| join_segments(flavor, segments);
        let app_data = match flavor {
            // APPDATA 缺失时退回 %USERPROFILE%\AppData\Roaming，这是它平常展开出来的值。
            PathFlavor::Windows => match environment.get("APPDATA").filter(|v| !v.is_empty()) {
                Some(app_data) => join(&[app_data, "quotanest"]),
                None => join(&[&home, "AppData", "Roaming", "quotanest"]),
            },
            _ => join(&[&home, ".quotanest"]),
        };

        let application_directories = match flavor {
            PathFlavor::MacOs => vec!["/Applications".to_string(), join(&[&home, "Applications"])],
            // Linux 与 Windows 没有「应用包」惯例。
            _ => Vec::new(),
        };

        // 守护进程被 launchd / systemd user unit / 计划任务拉起时 PATH 很短（通常只有
        // 系统默认路径），所以把常见的 Agent 安装目录排在前面，PATH 拆开接在后面。
        let mut search_path = match flavor {
            PathFlavor::MacOs => vec![
                join(&[&home, ".local", "bin"]),
                "/opt/homebrew/bin".to_string(),
                "/usr/local/bin".to_string(),
                join(&[&home, ".bun", "bin"]),
            ],
            PathFlavor::Linux => vec![
                join(&[&home, ".local", "bin"]),
                "/usr/local/bin".to_string(),
                join(&[&home, ".bun", "bin"]),
            ],
            // APPDATA 缺失时 npm 全局目录无法确定，直接省略。
            PathFlavor::Windows => {
                let mut dirs = vec![join(&[&home, ".local", "bin"])];
                if let Some(app_data) = environment.get("APPDATA").filter(|v| !v.is_empty()) {
                    dirs.push(join(&[app_data, "npm"]));
                }
                dirs
            }
        };
        if let Some(path) = environment.get("PATH") {
            search_path.extend(
                path.split(flavor.search_path_separator())
                    .map(str::to_string),
            );
        }

        // Windows 上 npm 全局安装的 CLI 是 `.cmd` 包装脚本，所以扩展名不止一个；
        // 定位器据此拼文件名，adapter 里不出现 `.cmd`。
        let executable_extensions = match flavor {
            PathFlavor::Windows => vec![
                ".exe".to_string(),
                ".cmd".to_string(),
                ".bat".to_string(),
                String::new(),
            ],
            _ => vec![String::new()],
        };

        Ok(Self {
            flavor,
            home,
            app_data,
            application_directories,
            executable_search_path: dedupe_non_empty(search_path),
            executable_extensions,
        })
    }

    /// 这套路径属于哪个平台。
    pub const fn flavor(&self) -> PathFlavor {
        self.flavor
    }

    /// 子进程使用与定位器一致的搜索路径，脚本的解释器也能在常见安装目录中找到。
    pub(crate) fn subprocess_path(&self) -> String {
        self.executable_search_path
            .join(&self.flavor.search_path_separator().to_string())
    }
}

impl PlatformPaths for HostPaths {
    fn home(&self) -> &str {
        &self.home
    }

    fn app_data(&self) -> &str {
        &self.app_data
    }

    fn application_directories(&self) -> &[String] {
        &self.application_directories
    }

    fn executable_search_path(&self) -> &[String] {
        &self.executable_search_path
    }

    fn executable_extensions(&self) -> &[String] {
        &self.executable_extensions
    }

    fn join(&self, segments: &[&str]) -> String {
        join_segments(self.flavor, segments)
    }
}
