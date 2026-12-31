//! core `PlatformFileSystem` 端口在真实文件系统上的实现，三平台共用一套逻辑。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::ports::{FileInfo, PlatformFileSystem, PortError, PortResult};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::mpsc;

use super::watcher::watch_directory;

/// 用 `tokio::fs` 实现 [`PlatformFileSystem`]。无状态，装配时直接 `IoFileSystem`。
#[derive(Debug, Clone, Copy, Default)]
pub struct IoFileSystem;

impl IoFileSystem {
    /// 无状态，可以共享同一个实例。
    pub const fn new() -> Self {
        Self
    }
}

/// 把修改时间截到毫秒。
///
/// 这里有三个互不相同的精度，不收敛就会**重启后每轮全量重读**：
///
/// | 来源 | 精度 | 本机实测 |
/// | --- | --- | --- |
/// | 文件系统（APFS） | 纳秒 | `1789865985.616563916` |
/// | 存档里的 `ReadOffset.modified` | 微秒（`modified_us` 是微秒 epoch 整数列） | — |
/// | 已有存档里存着的值 | **毫秒** | `…616Z`，微秒分量恒为 0 |
///
/// 配方层用 `modified` 相等判断「文件变没变」。纳秒值存进去会被序列化截掉、
/// 读出来与新 `stat` 永远不等，于是每一轮都认为文件变过。
///
/// 截到**毫秒**而不是微秒，是因为已有存档（含从 `store.json` 导入的那些）里的值就是毫秒精度：
/// 改成微秒会让每个已存偏移在升级后各比不等一次，白白触发一轮全量重读。
fn truncate_to_millis(value: DateTime<Utc>) -> DateTime<Utc> {
    // 用减法只是写法选择，不是安全性差异。先前这里写着「`with_nanosecond` 会把闰秒
    // 表示打散」，那句话是错的（2026-09-19 由独立审查实测推翻）：闰秒在 chrono 里是
    // 「秒记 59、纳秒进第二个 10^9」，而 `with_nanosecond` 接受 0..2×10^9，照收不误，
    // 两种写法对 `ns=1_616_563_916` 给出完全相同的结果。
    let submilli = value.timestamp_subsec_nanos() % 1_000_000;
    value - TimeDelta::nanoseconds(i64::from(submilli))
}

#[async_trait]
impl PlatformFileSystem for IoFileSystem {
    async fn exists(&self, path: &str) -> bool {
        // 跟随符号链接：调用方问的是「这个路径指向的东西」。
        tokio::fs::metadata(path).await.is_ok()
    }

    async fn stat(&self, path: &str) -> Option<FileInfo> {
        let metadata = tokio::fs::metadata(path).await.ok()?;
        Some(FileInfo::new(
            metadata.len(),
            // 端口约定 modified 是 UTC；取不到修改时间的文件系统退回纪元零点，
            // 调用方只拿它比「变没变」，不会因为缺一个时间就读不下去。
            metadata
                .modified()
                .ok()
                .map_or_else(DateTime::<Utc>::default, |time| {
                    truncate_to_millis(DateTime::<Utc>::from(time))
                }),
            metadata.is_dir(),
            file_identity(&metadata),
        ))
    }

    async fn read_as_string(&self, path: &str) -> PortResult<String> {
        // 非法 UTF-8 一律报错。整份读取的用途是读配置与档案，
        // 坏字节意味着文件本身有问题，静默替换只会把问题推后。
        tokio::fs::read_to_string(path)
            .await
            .map_err(|error| classify(&error))
    }

    async fn read_bytes(&self, path: &str, start: u64) -> PortResult<Vec<u8>> {
        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|error| classify(&error))?;
        let length = file
            .metadata()
            .await
            .map_err(|error| classify(&error))?
            .len();
        // start 越界（等于或超过文件长度）视为「没有新内容」，返回空而不是报错，
        // 方便调用方在增量读日志时无脑轮询。
        if start >= length {
            return Ok(Vec::new());
        }
        file.seek(std::io::SeekFrom::Start(start))
            .await
            .map_err(|error| classify(&error))?;
        let mut buffer = Vec::with_capacity((length - start) as usize);
        file.read_to_end(&mut buffer)
            .await
            .map_err(|error| classify(&error))?;
        Ok(buffer)
    }

    async fn list(&self, directory: &str, recursive: bool) -> PortResult<Vec<String>> {
        let root = PathBuf::from(directory);
        // 与 read_as_string 的行为保持一致：目标不存在就直接返回 Err，不返回空列表
        // 掩盖问题。
        if !tokio::fs::metadata(&root)
            .await
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            return Err(PortError::new("NoSuchDirectory"));
        }

        let base = absolute_base(&root);
        let mut paths = Vec::new();
        let mut pending = VecDeque::from([root.clone()]);
        while let Some(current) = pending.pop_front() {
            let mut entries = match tokio::fs::read_dir(&current).await {
                Ok(entries) => entries,
                Err(error) if current == root => return Err(classify(&error)),
                Err(error) => {
                    // 后代目录的权限或删除竞态只影响这棵子树。诊断留本机，不进入报告。
                    eprintln!("采集跳过不可读子目录 {}：{}", current.display(), error);
                    continue;
                }
            };
            loop {
                let entry = match entries.next_entry().await {
                    Ok(Some(entry)) => entry,
                    Ok(None) => break,
                    Err(error) if current == root => return Err(classify(&error)),
                    Err(error) => {
                        eprintln!("采集跳过子目录剩余条目 {}：{}", current.display(), error);
                        break;
                    }
                };
                // 不跟随符号链接：避免成环导致递归列举卡死或重复计数。
                // 用 symlink_metadata，链接本身既不算文件也不下钻。
                let Ok(metadata) = tokio::fs::symlink_metadata(entry.path()).await else {
                    continue;
                };
                if metadata.is_file() {
                    paths.push(to_absolute(&base, &entry.path()));
                } else if recursive && metadata.is_dir() {
                    pending.push_back(entry.path());
                }
            }
        }
        Ok(paths)
    }

    async fn list_directories(&self, directory: &str) -> PortResult<Vec<String>> {
        let root = PathBuf::from(directory);
        if !tokio::fs::metadata(&root)
            .await
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            return Err(PortError::new("NoSuchDirectory"));
        }

        let base = absolute_base(&root);
        let mut entries = tokio::fs::read_dir(&root)
            .await
            .map_err(|error| classify(&error))?;
        let mut dirs = Vec::new();
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| classify(&error))?
        {
            // 不跟随符号链接，与 `list` 的安全边界一致。
            let Ok(metadata) = tokio::fs::symlink_metadata(entry.path()).await else {
                continue;
            };
            if metadata.is_dir() {
                dirs.push(to_absolute(&base, &entry.path()));
            }
        }
        Ok(dirs)
    }

    async fn write_as_string(&self, path: &str, contents: &str) -> PortResult<()> {
        // 按需创建父目录，调用方不用先手动 mkdir -p。
        if let Some(parent) = Path::new(path).parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|error| classify(&error))?;
        }
        tokio::fs::write(path, contents)
            .await
            .map_err(|error| classify(&error))
    }

    fn watch(&self, directory: &str) -> PortResult<mpsc::Receiver<String>> {
        watch_directory(directory)
    }
}

/// 把 `io::Error` 压成一个类型名级别的摘要。
///
/// 端口的 `PortError::summary` 是 `&'static str`，**没法把路径 format! 进来**——
/// `io::Error` 的 `to_string()` 常常带着本机绝对路径，原样转出去就等于把「报告里
/// 没有完整路径字段」这条隐私保证从侧门漏掉。要定位细节靠本地日志，不靠这个值。
fn classify(error: &std::io::Error) -> PortError {
    match error.kind() {
        std::io::ErrorKind::NotFound => PortError::new("NoSuchFile"),
        std::io::ErrorKind::PermissionDenied => PortError::new("PermissionDenied"),
        std::io::ErrorKind::InvalidData => PortError::new("InvalidEncoding"),
        _ => PortError::new("IoFailure"),
    }
}

/// 列举结果要给绝对路径。`directory` 本来就是绝对路径时不动它；是相对路径时拿当前
/// 工作目录补齐。**不解析符号链接**——调用方拿到的路径要能原样拼回去。
fn absolute_base(root: &Path) -> Option<PathBuf> {
    if root.is_absolute() {
        None
    } else {
        std::env::current_dir().ok()
    }
}

/// 见 [`absolute_base`]。
fn to_absolute(base: &Option<PathBuf>, path: &Path) -> String {
    match base {
        Some(base) => base.join(path).to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

/// 文件身份：同一路径被换成另一个文件时会变的那个数。unix 上是 inode。
#[cfg(unix)]
fn file_identity(metadata: &std::fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;

    Some(metadata.ino())
}

/// 非 unix 上取创建时间的微秒 epoch：换成新文件时它会变。取不到就是 `None`，
/// 调用方退回只按大小与 mtime 判重写。
#[cfg(not(unix))]
fn file_identity(metadata: &std::fs::Metadata) -> Option<u64> {
    let created = DateTime::<Utc>::from(metadata.created().ok()?);
    u64::try_from(created.timestamp_micros()).ok()
}

/// 把文件权限收紧到「只有属主读写」。
///
/// 配对令牌、账号标识密钥与整份账本都落在家目录下，按默认权限建出来是 0644；
/// macOS 家目录的组是 staff，同机其他用户读得到。非 unix 平台直接成功：Windows 上
/// 用户目录的 ACL 本身已经把访问限制在属主。
#[cfg(unix)]
pub fn restrict_to_owner(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

/// 见 unix 版本。
#[cfg(not(unix))]
pub fn restrict_to_owner(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn 不可读子目录不阻断正常转录() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("good.jsonl");
        let blocked = root.path().join("blocked");
        std::fs::write(&good, "{}\n").unwrap();
        std::fs::create_dir(&blocked).unwrap();
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let denied = std::fs::read_dir(&blocked).is_err();
        let result = IoFileSystem.list(root.path().to_str().unwrap(), true).await;
        let root_result = IoFileSystem.list(blocked.to_str().unwrap(), true).await;
        // 先恢复权限再断言，失败时也能正常清理临时目录。
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap(), vec![good.to_string_lossy().into_owned()]);
        // root 用户可能绕过权限；普通用户下同时钉住根目录不可读仍返回错误。
        if denied {
            assert!(root_result.is_err());
        }
    }
}
