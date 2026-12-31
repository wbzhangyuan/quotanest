//! 生产时钟 `SystemClock` 的用例。
//!
//! 这个文件存在的理由只有一条：**钉住「生产的『现在』是墙钟」**。
//! 它曾经不是——生产复用了 core 的 `TokioClock`，那是「启动时取一次墙钟当基准，
//! 之后加上运行时单调时钟的增量」。那个语义是为测试的虚拟时间设计的，
//! 派生出来的墙钟不跟随系统的时间校正。而「现在」会经 `report.generatedAt`
//! 出境，也决定存档保留期裁剪、回合过期判定与读取节奏。
//!
//! 判别这两种实现的办法是 `#[tokio::test(start_paused = true)]`：
//! 暂停的运行时里虚拟时间可以任意推进，而墙钟照常只走真实的那几微秒。
//! 派生实现会跟着虚拟时间跳走，直读墙钟的不会。

use chrono::{TimeDelta, Utc};
use quotanest_collector::platform::system_clock;
use quotanest_core::ports::Clock;

/// `now()` 就是墙钟：与 `Utc::now()` 的差在一次调用的开销以内。
#[tokio::test]
async fn now_与墙钟一致() {
    let clock = system_clock();

    let before = Utc::now();
    let reading = clock.now();
    let after = Utc::now();

    assert!(
        reading >= before && reading <= after,
        "生产时钟的 now() 应当落在两次墙钟读数之间：{before} <= {reading} <= {after}"
    );
}

/// **反向验证的那一条**：把生产时钟换回「基准 + 单调增量」的形状，这条会红。
///
/// `start_paused` 下虚拟时间被推进一小时；派生实现的 `now()` 会跟着跳走一小时，
/// 直读墙钟的只走真实经过的那点时间。
#[tokio::test(start_paused = true)]
async fn now_不跟着_tokio_的虚拟时间走() {
    let clock = system_clock();

    let before = clock.now();
    tokio::time::advance(std::time::Duration::from_secs(3600)).await;
    let after = clock.now();

    let moved = after - before;
    assert!(
        moved.abs() < TimeDelta::seconds(60),
        "虚拟时间推进一小时，墙钟不该跟着跳；这里跳了 {moved}"
    );
}

/// 同一条判别，换成 `sleep()` 驱动虚拟时间：暂停的运行时在所有任务空闲时
/// 会自动推进到下一个到期点，`sleep` 三小时不花真实时间，而 `now()` 纹丝不动。
#[tokio::test(start_paused = true)]
async fn sleep_走虚拟时间_但_now_不受影响() {
    let clock = system_clock();

    let before = clock.now();
    let wall_before = Utc::now();
    clock.sleep(TimeDelta::hours(3)).await;
    let elapsed_wall = Utc::now() - wall_before;

    assert!(
        elapsed_wall < TimeDelta::seconds(5),
        "sleep 应当走虚拟时间、立刻返回，实际花了 {elapsed_wall}"
    );
    assert!(
        (clock.now() - before).abs() < TimeDelta::seconds(60),
        "睡了三小时虚拟时间之后，墙钟仍然只该走真实经过的那点时间"
    );
}

/// 负时长立刻返回：该做的事早就到点了。
#[tokio::test]
async fn 负时长立刻返回() {
    let clock = system_clock();

    let started = Utc::now();
    clock.sleep(TimeDelta::seconds(-30)).await;

    assert!(
        Utc::now() - started < TimeDelta::seconds(1),
        "负时长不该真的等"
    );
}

/// 装成 trait 对象也一样：应用层持有的正是 `Arc<dyn Clock>`。
#[tokio::test(start_paused = true)]
async fn 装成_trait_对象之后仍然是墙钟() {
    let clock: std::sync::Arc<dyn Clock> = std::sync::Arc::new(system_clock());

    let before = clock.now();
    tokio::time::advance(std::time::Duration::from_secs(3600)).await;

    assert!(
        (clock.now() - before).abs() < TimeDelta::seconds(60),
        "trait 对象背后还是墙钟，不该跟着虚拟时间跳"
    );
    assert!(
        (clock.now() - Utc::now()).abs() < TimeDelta::seconds(5),
        "而且要与墙钟同步"
    );
}
