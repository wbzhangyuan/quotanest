//! 跨层回归：真实 `stat` 的修改时间经存档往返之后，必须还等于自己。
//!
//! 这条不属于任何单层的对照移植，它钉的是一个**只在三层接缝处出现**的缺陷，
//! 2026-09-19 真实发生过：
//!
//! - `platform::IoFileSystem::stat` 从文件系统拿到**纳秒**精度的修改时间；
//! - `store::SqliteStore` 把它写进 `at_us` 那类**微秒 epoch 整数列**；
//! - `recipes::jsonl_activity` 用**精确相等**判断文件变没变。
//!
//! 三者不收敛时，存进去的值被截断、读出来与新 `stat` 永远不等，
//! 于是**重启之后每一轮都判定文件已变、全量重读**。
//!
//! 单层测试都接不住它：平台层的假实现不会产生纳秒，配方层的测试用假平台，
//! 存储层只看自己写了什么。**所以这条用例必须跨层，用真文件、真 stat、真落盘、真重新打开。**
//!
//! 精度收敛到毫秒（不是微秒）的理由见 `platform::file_system::truncate_to_millis`。

use std::sync::Arc;

use quotanest_collector::platform::IoFileSystem;
use quotanest_collector::store::{SqliteStore, SqliteStoreOptions};
use quotanest_core::ports::{Clock, PlatformFileSystem, ReadOffset, Store};
use quotanest_core::testing::TokioClock;
use tempfile::TempDir;

#[tokio::test]
async fn 真实_stat_的修改时间经_store_往返后仍然相等() {
    let root = TempDir::with_prefix("restart-offset-parity").expect("临时目录建得出来");
    let log = root.path().join("journal.jsonl");
    std::fs::write(&log, "{\"a\":1}\n").expect("写得下去");
    let log = log.to_string_lossy().into_owned();
    let store_path = root.path().join("store.sqlite");

    // 这条用例不关心时间推进，只关心存档往返，时钟给个固定基准即可。
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(
        "2026-09-19T05:46:00Z".parse().expect("这是个合法时间"),
    ));

    // 1. 真 stat：文件系统这里给的是纳秒精度。
    let info = IoFileSystem.stat(&log).await.expect("刚写的文件在");

    // 2. 真落盘：写进 store.sqlite 的微秒 epoch 整数列，方法返回即已提交。
    {
        let store = SqliteStore::open(SqliteStoreOptions::new(&store_path, Arc::clone(&clock)))
            .expect("新建存档不该失败");
        store.save_offset(
            &log,
            ReadOffset::with_stat(info.size, info.size, info.modified),
        );
    }

    // 3. 重新打开——这一步模拟「守护进程重启」，值要从磁盘解析回来。
    let store =
        SqliteStore::open(SqliteStoreOptions::new(&store_path, clock)).expect("读得回自己写的存档");
    let reloaded = store.offset(&log).expect("偏移还在");

    // 4. 再 stat 一次，与重新载入的值比——配方层判断「文件变没变」就是这么比的。
    let again = IoFileSystem.stat(&log).await.expect("文件还在");

    assert_eq!(
        reloaded.modified,
        Some(again.modified),
        "存档里的修改时间与重新 stat 的值对不上：\
         存的是 {:?}，新 stat 是 {}。\
         这会让重启后每一轮都把这个文件当成被改过，全量重读。",
        reloaded.modified,
        again.modified
    );
    assert_eq!(reloaded.size, Some(again.size), "大小也该原样往返");
}
