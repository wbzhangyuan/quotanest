//! 目录监听：core `PlatformFileSystem::watch` 在 `notify` 上的实现。
//!
//! 不做去抖（debounce）：端口文档已写明那是调用方的责任，这里只做最薄的转换。

use std::path::{Path, PathBuf};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use quotanest_core::ports::{PortError, PortResult};
use tokio::sync::mpsc;

/// 通道容量。满了就丢，端口文档写明了这样不丢信息：通道满意味着已经有一条没被
/// 消费的「有变化」排在那里，再丢几条重复的不改变结果。
const CHANNEL_CAPACITY: usize = 64;

/// 监听 `directory` 下的变化，产出发生变化的文件路径。
///
/// 返回的接收端**被 drop 就等于退订**：底层的 `notify` 监听器活在一个只等
/// 「接收端没了」的任务里，接收端一丢，任务结束，监听器跟着析构。
///
/// 目录不存在、平台不支持时返回 `Err`，调用方当作「盯不上」处理即可，不致命——
/// 兜底定时器照样会读。
pub fn watch_directory(directory: &str) -> PortResult<mpsc::Receiver<String>> {
    let requested = PathBuf::from(directory);
    // FSEvents（macOS）回报的是**解析过符号链接**的真实路径：`/var/folders/...` 会变成
    // `/private/var/folders/...`，与调用方给的目录对不上。先记下真实路径，事件回来时
    // 再把前缀换回调用方给的那个写法，调用方拿到的路径才拼得回去。
    let resolved = std::fs::canonicalize(&requested).unwrap_or_else(|_| requested.clone());

    let (sender, receiver) = mpsc::channel(CHANNEL_CAPACITY);
    let events_sender = sender.clone();
    let rebase_from = resolved.clone();
    let rebase_to = requested.clone();

    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else {
            // 监听本身出错（句柄失效、队列溢出）不致命：这一条丢掉，后面的照收。
            return;
        };
        for path in event.paths {
            let path = rebase(&path, &rebase_from, &rebase_to);
            // 端口要求用 try_send 而不是 send().await：盯目录的那一侧绝不能被调用方的
            // 处理速度反压住。
            let _ = events_sender.try_send(path);
        }
    })
    .map_err(|_| PortError::new("WatchFailed"))?;

    // 递归盯整棵子树：转录按项目分子目录存，只盯顶层会漏。
    watcher
        .watch(&requested, RecursiveMode::Recursive)
        .map_err(|_| PortError::new("WatchFailed"))?;

    keep_alive_until_unsubscribed(watcher, sender);
    Ok(receiver)
}

/// 把 `path` 里的 `from` 前缀换成 `to`，换不上就原样返回。
fn rebase(path: &Path, from: &Path, to: &Path) -> String {
    match path.strip_prefix(from) {
        Ok(relative) => to.join(relative).to_string_lossy().into_owned(),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// 让 `watcher` 一直活到接收端被 drop 为止。
///
/// `notify` 的监听器一析构就停止投递，而调用方手里只有接收端，没地方存监听器，
/// 所以找个任务替它拿着，等 `sender.closed()`（接收端 drop 时完成）再放手。
/// 有 tokio 运行时就挂在运行时上；没有（例如同步的装配代码里先建好监听）就起一条
/// 线程跑个单线程运行时，免得直接 panic。
fn keep_alive_until_unsubscribed(watcher: RecommendedWatcher, sender: mpsc::Sender<String>) {
    let job = async move {
        let _watcher = watcher;
        sender.closed().await;
    };
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            handle.spawn(job);
        }
        Err(_) => {
            std::thread::spawn(move || {
                match tokio::runtime::Builder::new_current_thread().build() {
                    Ok(runtime) => runtime.block_on(job),
                    // 连运行时都建不起来时只能放弃这次订阅：监听器随 job 一起析构，
                    // 接收端收完即止，调用方按「盯不上」处理。
                    Err(_) => drop(job),
                }
            });
        }
    }
}
