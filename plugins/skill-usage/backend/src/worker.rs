//! 非阻塞后台扫描与共享状态协调：保证 RPC 即时返回，关停时在有限超时内回收后台线程并清理临时文件。
use crate::{
    aggregate::{SummaryResponse, TimeRange, build_summary, format_iso_utc},
    cache::{
        CacheFile, CachedFileEntry, cleanup_temp_cache_file, load_cache,
        save_cache_atomic_cancellable,
    },
    inventory::{SkillEntry, scan_enabled_skills},
    parser::parse_jsonl_file_cancellable,
    paths::{PathEntry, ScanRoots},
};
use serde::Serialize;
use serde_json::json;
use std::{
    any::Any,
    collections::BTreeMap,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, UNIX_EPOCH},
};
use zyglance_plugin_sdk::Event;

const STOP_JOIN_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshResult {
    pub started: bool,
    pub scanning: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PathsResponse {
    pub paths: Vec<PathEntry>,
    pub data_directory: String,
    pub cache_path: String,
    pub cache_entries: usize,
    pub scanning: bool,
    pub updated_at: Option<String>,
    pub last_error: Option<String>,
}

struct SharedState {
    inventory: Vec<SkillEntry>,
    cache: CacheFile,
    scanning: bool,
    updated_at: Option<String>,
    last_error: Option<String>,
    dirty: bool,
    pending_force_rescan: bool,
}

struct ScanGuard {
    shared: Arc<Mutex<SharedState>>,
    cache_path: PathBuf,
    done_tx: Option<mpsc::SyncSender<()>>,
    settled: bool,
}

impl Drop for ScanGuard {
    fn drop(&mut self) {
        if !self.settled {
            cleanup_temp_cache_file(&self.cache_path);
            let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            state.scanning = false;
            state.pending_force_rescan = false;
            if state.last_error.is_none() {
                state.last_error = Some("后台扫描线程意外中断，已恢复可重试状态".into());
            }
            state.dirty = true;
        }
        if let Some(tx) = self.done_tx.take() {
            let _ = tx.try_send(());
        }
    }
}

fn panic_payload_message(payload: &(dyn Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_string()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        "未知异常".to_string()
    }
}

/// 在 `catch_unwind` 与 Drop 守卫保护下执行后台扫描任务；无论发生何种 panic 均复位 `scanning` 并上报 `lastError` 与 `changed`。
fn run_guarded_scan_task<F>(
    shared: Arc<Mutex<SharedState>>,
    cache_path: PathBuf,
    done_tx: mpsc::SyncSender<()>,
    task: F,
) where
    F: FnOnce(),
{
    let mut guard = ScanGuard {
        shared: Arc::clone(&shared),
        cache_path: cache_path.clone(),
        done_tx: Some(done_tx),
        settled: false,
    };

    if let Err(payload) = catch_unwind(AssertUnwindSafe(task)) {
        let reason = panic_payload_message(payload.as_ref());
        cleanup_temp_cache_file(&cache_path);
        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
        state.scanning = false;
        state.pending_force_rescan = false;
        state.last_error = Some(format!("后台扫描异常：{reason}"));
        state.dirty = true;
    }

    guard.settled = true;
}

pub struct SkillUsageWorker {
    roots: ScanRoots,
    data_dir: PathBuf,
    cache_path: PathBuf,
    shared: Arc<Mutex<SharedState>>,
    cancel: Arc<AtomicBool>,
    scan_thread: Mutex<Option<(JoinHandle<()>, mpsc::Receiver<()>)>>,
}

impl SkillUsageWorker {
    /// 加载已有本地缓存并立即返回，同时在后台线程启动首次增量刷新。
    pub fn new(roots: ScanRoots, data_dir: PathBuf) -> Self {
        let cache_path = data_dir.join("scan-cache.json");
        let cache = load_cache(&cache_path);
        let shared = Arc::new(Mutex::new(SharedState {
            inventory: Vec::new(),
            cache,
            scanning: false,
            updated_at: None,
            last_error: None,
            dirty: false,
            pending_force_rescan: false,
        }));
        let worker = Self {
            roots,
            data_dir,
            cache_path,
            shared,
            cancel: Arc::new(AtomicBool::new(false)),
            scan_thread: Mutex::new(None),
        };
        let _ = worker.trigger_scan(false);
        worker
    }

    /// 从内存立即聚合返回指定时间范围的统计摘要。
    pub fn summary(&self, range: TimeRange, now_ms: i64) -> SummaryResponse {
        let state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        build_summary(
            &state.inventory,
            &state.cache,
            &self.roots,
            range,
            now_ms,
            state.scanning,
            state.updated_at.clone(),
            state.last_error.clone(),
        )
    }

    /// 异步触发扫描；`force: true` 时清空缓存全量重扫。
    pub fn trigger_scan(&self, force: bool) -> RefreshResult {
        if self.cancel.load(Ordering::SeqCst) {
            return RefreshResult {
                started: false,
                scanning: false,
            };
        }
        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if state.scanning {
            if force {
                state.pending_force_rescan = true;
                return RefreshResult {
                    started: true,
                    scanning: true,
                };
            }
            return RefreshResult {
                started: false,
                scanning: true,
            };
        }
        state.scanning = true;
        state.pending_force_rescan = false;
        if force {
            state.cache = CacheFile::default();
        }
        let seed_cache = state.cache.clone();
        drop(state);

        self.spawn_scan_thread(seed_cache, force);
        RefreshResult {
            started: true,
            scanning: true,
        }
    }

    pub fn paths(&self) -> PathsResponse {
        let state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        PathsResponse {
            paths: self.roots.path_statuses(),
            data_directory: self.data_dir.to_string_lossy().to_string(),
            cache_path: self.cache_path.to_string_lossy().to_string(),
            cache_entries: state.cache.entries.len(),
            scanning: state.scanning,
            updated_at: state.updated_at.clone(),
            last_error: state.last_error.clone(),
        }
    }

    /// 供 `host.tick` 消费后台扫描完成事件。
    pub fn take_changed_event(&self) -> Option<Event> {
        let mut state = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if !state.dirty {
            return None;
        }
        state.dirty = false;
        Some(Event {
            name: "changed".into(),
            payload: json!({
                "scanning": state.scanning,
                "updatedAt": state.updated_at,
                "cacheEntries": state.cache.entries.len(),
                "lastError": state.last_error,
            }),
        })
    }

    /// 置取消标记，并在默认 1.5s 超时内等待并 join 后台扫描线程，随后清理同目录临时文件。
    pub fn stop(&self) {
        self.stop_with_timeout(STOP_JOIN_TIMEOUT);
    }

    /// 可配置等待超时的关停回收方法（返回是否成功在超时内完成 join）。
    pub fn stop_with_timeout(&self, timeout: Duration) -> bool {
        self.cancel.store(true, Ordering::SeqCst);
        let thread_entry = self
            .scan_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let joined = if let Some((handle, done_rx)) = thread_entry {
            match done_rx.recv_timeout(timeout) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = handle.join();
                    true
                }
                Err(mpsc::RecvTimeoutError::Timeout) => false,
            }
        } else {
            true
        };
        cleanup_temp_cache_file(&self.cache_path);
        joined
    }

    fn spawn_scan_thread(&self, initial_cache: CacheFile, initial_force: bool) {
        // 先回收已结束的旧句柄，避免线程句柄累积。
        let previous = self
            .scan_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some((handle, done_rx)) = previous
            && matches!(
                done_rx.try_recv(),
                Ok(()) | Err(mpsc::TryRecvError::Disconnected)
            )
        {
            let _ = handle.join();
        }

        let roots = self.roots.clone();
        let cache_path = self.cache_path.clone();
        let shared = Arc::clone(&self.shared);
        let cancel = Arc::clone(&self.cancel);
        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);

        let handle = std::thread::spawn(move || {
            run_guarded_scan_task(Arc::clone(&shared), cache_path.clone(), done_tx, || {
                let mut seed_cache = initial_cache;
                let mut force = initial_force;

                loop {
                    if cancel.load(Ordering::SeqCst) {
                        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                        state.scanning = false;
                        break;
                    }

                    let (inventory, next_cache, save_err) =
                        run_scan_pass(&roots, &cache_path, &seed_cache, force, &cancel);

                    if cancel.load(Ordering::SeqCst) {
                        cleanup_temp_cache_file(&cache_path);
                        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                        state.scanning = false;
                        break;
                    }

                    let now_iso = format_iso_utc(chrono::Utc::now().timestamp_millis());
                    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                    state.inventory = inventory;
                    state.cache = next_cache;
                    state.updated_at = now_iso;
                    state.last_error = save_err;
                    state.dirty = true;

                    if state.pending_force_rescan {
                        state.pending_force_rescan = false;
                        state.cache = CacheFile::default();
                        seed_cache = CacheFile::default();
                        force = true;
                        continue;
                    }
                    state.scanning = false;
                    break;
                }
            });
        });

        *self.scan_thread.lock().unwrap_or_else(|e| e.into_inner()) = Some((handle, done_rx));
    }
}

fn run_scan_pass(
    roots: &ScanRoots,
    cache_path: &Path,
    previous_cache: &CacheFile,
    force: bool,
    cancel: &AtomicBool,
) -> (Vec<SkillEntry>, CacheFile, Option<String>) {
    let inventory = scan_enabled_skills(roots);
    let log_files = roots.collect_log_files();
    let mut next_entries: BTreeMap<String, CachedFileEntry> = BTreeMap::new();

    for log_file in log_files {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(meta) = fs::metadata(&log_file.path) else {
            continue;
        };
        let size = meta.len();
        let mtime_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let key = log_file.path.to_string_lossy().to_string();

        if !force
            && let Some(cached) = previous_cache.entries.get(&key)
            && cached.mtime_ms == mtime_ms
            && cached.size == size
            && cached.engine == log_file.engine
        {
            next_entries.insert(key, cached.clone());
            continue;
        }

        if let Ok(parsed) =
            parse_jsonl_file_cancellable(&log_file.path, log_file.engine, mtime_ms, cancel)
        {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            next_entries.insert(
                key,
                CachedFileEntry {
                    engine: log_file.engine,
                    mtime_ms,
                    size,
                    session_ts_ms: parsed.session_ts_ms,
                    skills: parsed.skills,
                },
            );
        }
    }

    let next_cache = CacheFile {
        version: crate::cache::CACHE_VERSION,
        entries: next_entries,
    };

    let save_err = if !cancel.load(Ordering::SeqCst) {
        save_cache_atomic_cancellable(cache_path, &next_cache, cancel).err()
    } else {
        cleanup_temp_cache_file(cache_path);
        None
    };

    (inventory, next_cache, save_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_scan_recovers_from_panic_resets_scanning_and_allows_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().join("data");
        let cache_path = data_dir.join("scan-cache.json");
        let roots = ScanRoots::from_home(tmp.path());

        let shared = Arc::new(Mutex::new(SharedState {
            inventory: Vec::new(),
            cache: CacheFile::default(),
            scanning: true,
            updated_at: None,
            last_error: None,
            dirty: false,
            pending_force_rescan: true,
        }));
        let worker = SkillUsageWorker {
            roots,
            data_dir,
            cache_path: cache_path.clone(),
            shared: Arc::clone(&shared),
            cancel: Arc::new(AtomicBool::new(false)),
            scan_thread: Mutex::new(None),
        };

        let (done_tx, done_rx) = mpsc::sync_channel::<()>(1);
        run_guarded_scan_task(Arc::clone(&shared), cache_path, done_tx, || {
            panic!("模拟扫描线程意外 panic");
        });
        assert!(done_rx.try_recv().is_ok());

        let summary = worker.summary(TimeRange::All, chrono::Utc::now().timestamp_millis());
        assert!(!summary.scanning, "panic 后 scanning 必须立即复位为 false");
        assert!(
            summary
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("模拟扫描线程意外 panic")),
            "expected readable lastError, got {:?}",
            summary.last_error
        );
        let event = worker
            .take_changed_event()
            .expect("panic 后必须标记 changed 以便 tick 通知前端");
        assert_eq!(event.name, "changed");
        assert_eq!(event.payload["scanning"], false);
        assert!(event.payload["lastError"].is_string());

        // 异常恢复后，后续 refresh 仍可正常重新触发并完成扫描。
        let retry = worker.trigger_scan(true);
        assert!(retry.started);
        let mut recovered = false;
        for _ in 0..50 {
            if let Some(ev) = worker.take_changed_event() {
                assert_eq!(ev.payload["scanning"], false);
                assert!(ev.payload["lastError"].is_null());
                recovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(recovered, "panic 恢复后 refresh 应能正常完成");
        worker.stop();
    }
}
