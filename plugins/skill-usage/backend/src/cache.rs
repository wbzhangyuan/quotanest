//! 增量文件扫描缓存：按 `path + mtime_ms + size` 跳过未变化日志，原子落盘并清理临时文件。
use crate::parser::{Engine, FileSkillHit};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

/// v2：每项命中按事件精确保存 `readTimestamps` 与 `maintTimestamps`，支持跨窗口精准裁剪。
pub const CACHE_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CachedFileEntry {
    pub engine: Engine,
    pub mtime_ms: i64,
    pub size: u64,
    pub session_ts_ms: i64,
    pub skills: Vec<FileSkillHit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CacheFile {
    pub version: u32,
    pub entries: BTreeMap<String, CachedFileEntry>,
}

impl Default for CacheFile {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// 加载已有增量缓存；缺失、版本不匹配或损坏时返回空缓存而不阻塞启动。
pub fn load_cache(path: &Path) -> CacheFile {
    let Ok(bytes) = fs::read(path) else {
        return CacheFile::default();
    };
    let Ok(cache) = serde_json::from_slice::<CacheFile>(&bytes) else {
        return CacheFile::default();
    };
    if cache.version != CACHE_VERSION {
        return CacheFile::default();
    }
    cache
}

/// 原子写入缓存文件：先写同目录临时文件再 rename，失败时自动清理临时文件。
pub fn save_cache_atomic(path: &Path, cache: &CacheFile) -> Result<(), String> {
    let never_cancel = AtomicBool::new(false);
    save_cache_atomic_cancellable(path, cache, &never_cancel)
}

/// 支持取消检查的原子写入：写前或替换前若收到取消信号，立即删除临时文件并保留旧缓存。
pub fn save_cache_atomic_cancellable(
    path: &Path,
    cache: &CacheFile,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Ok(());
    }
    let parent = path.parent().ok_or("缓存目录无效")?;
    fs::create_dir_all(parent).map_err(|e| format!("创建缓存目录失败：{e}"))?;
    let bytes = serde_json::to_vec(cache).map_err(|e| format!("序列化缓存失败：{e}"))?;
    if cancel.load(Ordering::SeqCst) {
        return Ok(());
    }
    let tmp = temp_cache_path(parent);
    let mut guard = TempFileGuard(Some(tmp.clone()));
    fs::write(&tmp, bytes).map_err(|e| format!("写入临时缓存失败：{e}"))?;
    if cancel.load(Ordering::SeqCst) {
        // guard 在此处析构，自动清理临时文件并保持旧缓存完好。
        return Ok(());
    }
    fs::rename(&tmp, path).map_err(|e| format!("替换缓存文件失败：{e}"))?;
    guard.disarm();
    Ok(())
}

/// 清理当前进程在缓存目录下残留的临时文件。
pub fn cleanup_temp_cache_file(cache_path: &Path) {
    if let Some(parent) = cache_path.parent() {
        let _ = fs::remove_file(temp_cache_path(parent));
    }
}

fn temp_cache_path(parent: &Path) -> PathBuf {
    parent.join(format!("scan-cache.json.tmp.{}", std::process::id()))
}
