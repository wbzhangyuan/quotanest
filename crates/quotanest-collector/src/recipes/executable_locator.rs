//! 配方：定位 Agent 客户端的可执行文件，以及按版本号给同目录下的候选文件排序。
//!
//! 只依赖 core 的 [`Platform`] / [`PlatformFileSystem`] 端口，不直接碰系统 IO：
//! 既方便用 `FakePlatform` 测试，也让三平台共用同一份查找逻辑。
//!
//! 版本比较返回 [`Ordering`]，方向是**新的排前面**。

use std::cmp::Ordering;

use quotanest_core::ports::{Platform, PlatformFileSystem};

/// 在给定的 `platform` 上定位一个可执行文件。
///
/// 查找顺序（先到先得，找到第一个命中就返回，不会继续找「更好」的）：
/// 1. 依次尝试 `explicit_candidates`（通常是 adapter 已知的绝对路径）；
///    命中条件是 `fs.stat` 非 `None` 且不是目录。
/// 2. 否则对 `platform.paths().executable_search_path()` 的每个目录、
///    `names` 的每个候选名、`platform.paths().executable_extensions()` 的每个
///    扩展名，按「目录最外层、名字中间、扩展名最内层」的三重循环顺序，
///    用 `paths.join(&[dir, &name_ext])` 拼出候选路径并同样判断。
///
/// 都没有命中时返回 `None`。这里不检查可执行位（POSIX 的 executable bit），
/// 因为 [`PlatformFileSystem`] 没有暴露这个信息。
///
/// 不需要 `explicit_candidates` 时传 `&[]`。
pub async fn locate_executable(
    platform: &dyn Platform,
    names: &[&str],
    explicit_candidates: &[&str],
) -> Option<String> {
    // 显式候选优先：adapter 明确知道路径时，不应该被搜索路径上的同名文件抢先。
    for candidate in explicit_candidates {
        if is_executable_candidate(platform.fs(), candidate).await {
            return Some((*candidate).to_string());
        }
    }

    let paths = platform.paths();
    // 三重循环顺序按契约固定：目录最外层，这样「更常用的安装目录」优先于
    // 「同一目录下的备选名字/扩展名」，符合 executable_search_path 本身的排序含义。
    for dir in paths.executable_search_path() {
        for name in names {
            for extension in paths.executable_extensions() {
                let file = format!("{name}{extension}");
                let candidate = paths.join(&[dir.as_str(), file.as_str()]);
                if is_executable_candidate(platform.fs(), &candidate).await {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

/// 候选路径命中的判定：存在且不是目录。
async fn is_executable_candidate(fs: &dyn PlatformFileSystem, path: &str) -> bool {
    matches!(fs.stat(path).await, Some(info) if !info.is_directory)
}

/// 列出 `directory` 下的文件（不递归），按文件名（路径最后一段）里的版本号
/// 自然序从新到旧排序。
///
/// `directory` 不存在时（[`PlatformFileSystem::list`] 返回 `Err`）视为「没有可选
/// 版本」，返回空列表，调用方不需要另外判断目录是否存在。
pub async fn newest_first(fs: &dyn PlatformFileSystem, directory: &str) -> Vec<String> {
    let Ok(mut files) = fs.list(directory, false).await else {
        return Vec::new();
    };
    files.sort_by(|a, b| compare_versions_desc(basename(a), basename(b)));
    files
}

/// 按版本号自然序比较两个文件名，供 [`newest_first`] 排序，也供以后其他配方复用。
///
/// 文件名先按 `.`、`-`、`_` 切成若干段；逐段比较：两段都是十进制整数时按数值
/// 比大小，否则按字符串比较。当其中一串的段全部比完、且前面每一段都相等时，
/// 段数更多的一侧视为更新的版本（例如 `1.9.0` 比 `1.9` 新）。
///
/// 方向是「新的排前面」：`a` 比 `b` 新时返回 [`Ordering::Less`]，直接传给
/// `sort_by` 就能得到从新到旧的顺序。
pub fn compare_versions_desc(a: &str, b: &str) -> Ordering {
    let segments_a = split_version_segments(a);
    let segments_b = split_version_segments(b);

    let length = segments_a.len().min(segments_b.len());
    for i in 0..length {
        let seg_a = segments_a[i];
        let seg_b = segments_b[i];
        let comparison = match (seg_a.parse::<i64>(), seg_b.parse::<i64>()) {
            // 两段都是十进制数字：按数值比较，避免 "9" 和 "10" 按字符串比较时排错。
            (Ok(num_a), Ok(num_b)) => num_a.cmp(&num_b),
            _ => seg_a.cmp(seg_b),
        };
        // 数值/字符串更大即更新，反过来得到「新在前」。
        if comparison != Ordering::Equal {
            return comparison.reverse();
        }
    }

    // 公共前缀内每段都相等：段数更多的一侧更新（1.9.0 比 1.9 新）。
    segments_b.len().cmp(&segments_a.len())
}

/// 版本号的分段规则：`.`、`-`、`_` 都算分隔符。
fn split_version_segments(name: &str) -> Vec<&str> {
    name.split(['.', '-', '_']).collect()
}

/// 取路径最后一段。`fs.list` 在真实实现里可能用 `/` 或 `\`（Windows）拼路径，
/// 这里两种分隔符都认，避免这个纯逻辑函数反过来依赖某个具体平台的约定。
fn basename(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        None => path,
        Some(index) => &path[index + 1..],
    }
}
