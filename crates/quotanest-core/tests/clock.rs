//! [`Clock`] 端口的语义：`now()` 跟着虚拟时间走、`sleep()` 在到期时刻醒、
//! 把 future 丢掉就是取消、负延时立刻返回。
//!
//! **刻意不测「同一刻到期的多个 sleep 谁先醒」**：tokio 的定时器轮对同一到期时刻
//! **不承诺** FIFO 唤醒顺序，写一条断言顺序的用例等于把不保证的行为钉成契约，
//! 将来换 tokio 版本就会莫名其妙地红。这里只钉「三条都在同一虚拟时刻醒」，
//! 顺序留给调度器——真要定序，靠的是数据（例如按到期时刻排好的队列），不是定时器。
//!
//! 测试里不需要任何「放行 N 轮事件循环」的推进：tokio 在所有任务空闲时会自动把
//! 虚拟时间推到下一个到期点，`a_loop_that_re_arms_keeps_advancing_without_manual_pumping`
//! 就是这一条的证据。

use std::sync::Arc;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use quotanest_core::ports::Clock;
use quotanest_core::testing::{FixedClock, TokioClock};
use tokio::sync::mpsc;

fn base() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap()
}

fn clock() -> Arc<dyn Clock> {
    Arc::new(TokioClock::new(base()))
}

/// `now 一律 UTC，且只随 advance 前进`（前半：起点与推进）。
#[tokio::test(start_paused = true)]
async fn now_follows_virtual_time() {
    let clock = clock();
    assert_eq!(clock.now(), base());

    clock.sleep(TimeDelta::minutes(90)).await;

    assert_eq!(clock.now(), base() + TimeDelta::minutes(90));
}

/// `now 一律 UTC，且只随 advance 前进`（后半：没人推就不动）。
///
/// 「推进」不是显式调用，而是有任务在睡；一次纯计算的 `.await` 让出之后
/// 没有到期的定时器，虚拟时间就停在原地。
#[tokio::test(start_paused = true)]
async fn now_does_not_move_on_its_own() {
    let clock = clock();
    tokio::task::yield_now().await;
    assert_eq!(clock.now(), base());
}

/// 到期回调按到期时间触发，触发时 now 正是到期时刻。
///
/// 两条并发的线各睡 30 秒与 10 秒；醒来的先后是 10 秒那条在前，而且醒来时
/// `now()` 正是自己的到期时刻，不是别人的。
#[tokio::test(start_paused = true)]
async fn two_sleeps_wake_in_due_order_and_now_is_the_due_instant() {
    let clock = clock();
    let (tx, mut rx) = mpsc::channel(4);

    for (name, seconds) in [("b", 30), ("a", 10)] {
        let clock = clock.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            clock.sleep(TimeDelta::seconds(seconds)).await;
            tx.send((name, clock.now())).await.unwrap();
        });
    }
    drop(tx);

    assert_eq!(
        rx.recv().await,
        Some(("a", base() + TimeDelta::seconds(10))),
        "10 秒那条先醒，且醒来时 now 是它自己的到期时刻"
    );
    assert_eq!(
        rx.recv().await,
        Some(("b", base() + TimeDelta::seconds(30)))
    );
    assert_eq!(rx.recv().await, None);
}

/// `同一刻到期的定时器按安排顺序触发`——**只移植「同刻醒」这半**。
///
/// 顺序不钉：tokio 对同一到期时刻的多个 sleep 不承诺 FIFO 唤醒顺序（见文件头）。
#[tokio::test(start_paused = true)]
async fn sleeps_due_at_the_same_instant_all_wake_at_that_instant() {
    let clock = clock();
    let (tx, mut rx) = mpsc::channel(4);

    for index in 0..3 {
        let clock = clock.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            clock.sleep(TimeDelta::seconds(5)).await;
            tx.send((index, clock.now())).await.unwrap();
        });
    }
    drop(tx);

    let mut woke = Vec::new();
    while let Some(entry) = rx.recv().await {
        woke.push(entry);
    }
    woke.sort();
    assert_eq!(
        woke,
        (0..3)
            .map(|index| (index, base() + TimeDelta::seconds(5)))
            .collect::<Vec<_>>()
    );
}

/// 回调里排的下一个定时器落在本次窗口内也会触发。
///
/// 这也是不移植 `settle(rounds)` 的直接证据：循环每轮重新等一次，不用手写推进轮数，
/// 所有任务空闲时 tokio 自己跳到下一个到期点。
#[tokio::test(start_paused = true)]
async fn a_loop_that_re_arms_keeps_advancing_without_manual_pumping() {
    let clock = clock();
    let mut woke = Vec::new();

    for _ in 0..3 {
        clock.sleep(TimeDelta::seconds(10)).await;
        woke.push(clock.now() - base());
    }

    assert_eq!(
        woke,
        vec![
            TimeDelta::seconds(10),
            TimeDelta::seconds(20),
            TimeDelta::seconds(30),
        ]
    );
}

/// 一条线睡长觉不挡另一条线跑完两轮——
/// 这正是 Scheduler 要的形状（额度线拉引擎的两分钟里，活动线照跑 30 秒一轮）。
#[tokio::test(start_paused = true)]
async fn a_long_sleep_on_one_task_does_not_block_another() {
    let clock = clock();
    let (tx, mut rx) = mpsc::channel(8);

    let slow = {
        let clock = clock.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            clock.sleep(TimeDelta::seconds(120)).await;
            tx.send(("slow", clock.now() - base())).await.unwrap();
        })
    };
    let fast = {
        let clock = clock.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            for _ in 0..2 {
                clock.sleep(TimeDelta::seconds(30)).await;
                tx.send(("fast", clock.now() - base())).await.unwrap();
            }
        })
    };
    drop(tx);
    slow.await.unwrap();
    fast.await.unwrap();

    let mut woke = Vec::new();
    while let Some(entry) = rx.recv().await {
        woke.push(entry);
    }
    assert_eq!(
        woke,
        vec![
            ("fast", TimeDelta::seconds(30)),
            ("fast", TimeDelta::seconds(60)),
            ("slow", TimeDelta::seconds(120)),
        ],
        "慢的那条没挡住快的那条，两轮 30 秒照跑"
    );
}

/// cancel 之后不再触发，isActive 变 false。
///
/// Rust 的取消就是把 future 丢掉：`select!` 里另一条分支先就绪，这条 sleep 当场
/// 被 drop，定时器随之消失，之后再怎么推进虚拟时间它都不会有任何效果。
/// `isActive` / `pendingTimers` 没有对应物——没有句柄可问，tokio 也不暴露待定定时器。
#[tokio::test(start_paused = true)]
async fn dropping_the_sleep_future_cancels_it() {
    let clock = clock();
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));

    {
        let fired = fired.clone();
        let long = async {
            clock.sleep(TimeDelta::seconds(5)).await;
            fired.store(true, std::sync::atomic::Ordering::SeqCst);
        };
        let short = clock.sleep(TimeDelta::seconds(1));
        tokio::select! {
            () = long => panic!("5 秒那条不该先就绪"),
            () = short => {}
        }
        // select! 结束，没被选中的 `long` 连同它里面的 sleep 一起被丢掉。
    }

    // 再推进 10 秒：被丢掉的定时器不会回来。
    clock.sleep(TimeDelta::seconds(10)).await;
    assert!(!fired.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(clock.now(), base() + TimeDelta::seconds(11));
}

/// 负延时按立刻到期处理。
#[tokio::test(start_paused = true)]
async fn a_negative_delay_completes_immediately() {
    let clock = clock();

    clock.sleep(TimeDelta::seconds(-5)).await;

    assert_eq!(clock.now(), base(), "立刻返回，虚拟时间一点没走");
}

/// 补充：`Arc<dyn Clock>` 也照样工作——应用层持有的正是 trait 对象。
#[tokio::test(start_paused = true)]
async fn the_clock_works_behind_a_trait_object() {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(base()));
    let handle = {
        let clock = clock.clone();
        tokio::spawn(async move {
            clock.sleep(TimeDelta::hours(3)).await;
            clock.now()
        })
    };
    assert_eq!(handle.await.unwrap(), base() + TimeDelta::hours(3));
}

// ============================================== FixedClock：钉死的「现在」

/// `FixedClock` 的「现在」不随虚拟时间走，`TokioClock` 走——两者的分工就在这一条。
///
/// 需要它的是断言 `observed_at` 之类具体时间字段的用例：一轮额度读取里
/// 「现在」被读了好几次，只要它会漂，断言就得从「等于某个时刻」退化成
/// 「落在某个区间」，而区间断言看不见「时间源接错了」。
#[tokio::test(start_paused = true)]
async fn fixed_clock_不随虚拟时间前进() {
    let fixed: Arc<dyn Clock> = Arc::new(FixedClock::new(base()));
    let ticking = clock();

    tokio::time::advance(std::time::Duration::from_secs(3600)).await;

    assert_eq!(fixed.now(), base(), "钉死的时钟不动");
    assert_eq!(
        ticking.now(),
        base() + TimeDelta::hours(1),
        "跟着运行时时钟的那个要动，否则这条用例没在比较两种东西"
    );
}

/// 多次读「现在」拿到的是同一个值：一轮读取里反复取时间不会拿到两个刻度。
#[tokio::test(start_paused = true)]
async fn fixed_clock_连读多次都是同一个时刻() {
    let clock: Arc<dyn Clock> = Arc::new(FixedClock::new(base()));

    let first = clock.now();
    clock.sleep(TimeDelta::minutes(5)).await;
    let second = clock.now();
    tokio::time::advance(std::time::Duration::from_secs(7)).await;
    let third = clock.now();

    assert_eq!((first, second, third), (base(), base(), base()));
}

/// `sleep()` 仍然走运行时的定时器：**时限与「现在」是两件事**，
/// 所以 `start_paused` 的用例不必真的等，睡三小时是瞬间的。
#[tokio::test(start_paused = true)]
async fn fixed_clock_的_sleep_照样走虚拟时间() {
    let clock: Arc<dyn Clock> = Arc::new(FixedClock::new(base()));
    let started = tokio::time::Instant::now();

    clock.sleep(TimeDelta::hours(3)).await;

    assert_eq!(
        tokio::time::Instant::now().duration_since(started),
        std::time::Duration::from_secs(3 * 3600),
        "虚拟时间该走满三小时"
    );
    assert_eq!(clock.now(), base(), "但「现在」不跟着走");
}

/// 负时长立刻返回，与 `TokioClock` 一致。
#[tokio::test(start_paused = true)]
async fn fixed_clock_的负时长立刻返回() {
    let clock: Arc<dyn Clock> = Arc::new(FixedClock::new(base()));
    let started = tokio::time::Instant::now();

    clock.sleep(TimeDelta::seconds(-5)).await;

    assert_eq!(tokio::time::Instant::now(), started);
}
