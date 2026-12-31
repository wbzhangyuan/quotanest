//! 读取节奏的用例：三档活跃周期、失败退避、强制刷新不受最小间隔约束。
//!
//! `agent_activity_of` 从快照推活跃档位的用例见 `tests/agent_activity.rs`。
//!
//! 「传本地时间」这类用例在这里表达成「带时区偏移的输入换算成 UTC 后，结果与
//! 直接传等价 UTC 瞬间完全相同」——`DateTime<Utc>` 从类型上就不可能是本地时间。

use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
use quotanest_core::domain::{AgentActivity, ReadCadence};

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, 0).unwrap()
}

// --------------------------------------------------------------- ReadCadence

/// 从未读过时立刻读，且返回值是 UTC。
#[test]
fn never_read_reads_immediately() {
    let cadence = ReadCadence::new();
    let now = at(10, 0);
    let next = cadence.next_read_at(AgentActivity::Quiet, None, 0, now, false);
    assert_eq!(next, now);
}

/// 三档活跃状态各自对应节奏表里的周期。
#[test]
fn three_activity_levels_map_to_their_intervals() {
    let cadence = ReadCadence::new();
    let last = at(10, 0);
    let now = last + TimeDelta::seconds(1);

    assert_eq!(
        cadence.next_read_at(AgentActivity::TurnRunning, Some(last), 0, now, false),
        last + TimeDelta::seconds(60)
    );
    assert_eq!(
        cadence.next_read_at(AgentActivity::SessionsIdle, Some(last), 0, now, false),
        last + TimeDelta::seconds(180)
    );
    assert_eq!(
        cadence.next_read_at(AgentActivity::Quiet, Some(last), 0, now, false),
        last + TimeDelta::seconds(300)
    );
}

/// 返回值可以早于 now，代表已经到期该立刻读。
#[test]
fn result_may_be_before_now() {
    let cadence = ReadCadence::new();
    let last = at(10, 0);
    // 早就超过运行中的 60 秒周期了。
    let now = last + TimeDelta::minutes(10);
    let next = cadence.next_read_at(AgentActivity::TurnRunning, Some(last), 0, now, false);
    assert!(next < now);
    assert_eq!(next, last + TimeDelta::seconds(60));
}

/// 最小间隔是硬下限，即便活跃周期更短，也不能更频繁地读。
#[test]
fn min_interval_is_a_hard_floor() {
    let short = ReadCadence {
        running: TimeDelta::seconds(10),
        min_interval: TimeDelta::seconds(60),
        ..ReadCadence::new()
    };
    let last = at(10, 0);
    let now = last + TimeDelta::seconds(1);
    assert_eq!(
        short.next_read_at(AgentActivity::TurnRunning, Some(last), 0, now, false),
        last + TimeDelta::seconds(60),
        "10 秒的活跃周期被 60 秒的最小间隔顶住"
    );
}

/// 连续失败按 min_interval × 2^n 退避，最终封顶在 15 分钟，且失败也占用最小间隔。
#[test]
fn consecutive_failures_back_off_exponentially_up_to_the_cap() {
    let cadence = ReadCadence::new();
    let last = at(10, 0);
    let now = last + TimeDelta::seconds(1);
    let next = |failures| {
        cadence.next_read_at(AgentActivity::TurnRunning, Some(last), failures, now, false)
    };

    // n=1 -> 60 × 2 = 120 秒
    assert_eq!(next(1), last + TimeDelta::seconds(120));
    // n=2 -> 60 × 4 = 240 秒
    assert_eq!(next(2), last + TimeDelta::seconds(240));
    // n=3 -> 60 × 8 = 480 秒（8 分钟），还没到封顶
    assert_eq!(next(3), last + TimeDelta::seconds(480));
    // n=4 -> 60 × 16 = 960 秒，超过 15 分钟封顶，被夹到 900 秒
    assert_eq!(next(4), last + TimeDelta::minutes(15));
    // n 更大也一直封顶在 15 分钟
    assert_eq!(next(10), last + TimeDelta::minutes(15));
}

/// 连续失败几十上百次，退避仍然封顶在 15 分钟，不会因整数溢出塌回最小间隔。
///
/// `1i64 << 64` 在 debug 构建直接 panic，所以绝不能先算倍数再判断。这条用例覆盖
/// 37/38（60 秒 × 2^n 刚好溢出 64 位微秒数的起点）、63/64（移位量到字长）
/// 以及 100/1000（移位量远超字长）。
#[test]
fn backoff_stays_capped_without_integer_overflow() {
    let cadence = ReadCadence::new();
    let last = at(10, 0);
    let now = last + TimeDelta::seconds(1);
    for failures in [37u32, 38, 40, 63, 64, 100, 1000, u32::MAX] {
        assert_eq!(
            cadence.next_read_at(AgentActivity::TurnRunning, Some(last), failures, now, false),
            last + TimeDelta::minutes(15),
            "连续失败 {failures} 次"
        );
    }
}

/// `min_interval` 为零时不 panic，直接封顶。
///
/// 算倍数要做整数除法，而整数除零是 panic。退化配置不该让
/// 守护进程崩，所以 `read_cadence.rs` 把 `min_us <= 0` 单独判成 `cap = 0`，让任何
/// 一次失败都走封顶分支——失败路径给最保守的 15 分钟，而不是一个错误的短间隔。
///
/// 这条用例就是钉住那一支：把 `cap` 的 `else { 0 }` 改成别的值（例如 `i64::MAX`），
/// 这里立刻变红。没有它，那个分支没有任何测试守着。
#[test]
fn zero_min_interval_falls_back_to_the_cap_instead_of_panicking() {
    let degenerate = ReadCadence {
        min_interval: TimeDelta::zero(),
        ..ReadCadence::new()
    };
    let last = at(10, 0);
    let now = last + TimeDelta::seconds(1);

    for failures in [1u32, 2, 40, 1000] {
        assert_eq!(
            degenerate.next_read_at(AgentActivity::TurnRunning, Some(last), failures, now, false),
            last + TimeDelta::minutes(15),
            "min_interval 为零、连续失败 {failures} 次时应封顶到 max_backoff"
        );
    }

    // 没有失败时不进退避分支，仍按基准周期走；零最小间隔顶不住任何东西。
    assert_eq!(
        degenerate.next_read_at(AgentActivity::TurnRunning, Some(last), 0, now, false),
        last + TimeDelta::seconds(60)
    );
}

/// 带时区偏移的时刻换算成 UTC 之后，结果与直接传等价 UTC 瞬间完全一致。
///
/// `DateTime<Utc>` 从类型上就不可能携带本地时区，所以这条验的是入口换算，
/// 不是「返回值会不会是本地时间」。
#[test]
fn offset_input_converted_to_utc_matches_the_equivalent_utc_input() {
    let cadence = ReadCadence::new();
    // 2026-09-18 18:00+08:00 与 2026-09-18 10:00Z 是同一瞬间。
    let offset = FixedOffset::east_opt(8 * 3600).unwrap();
    let local_last = offset.with_ymd_and_hms(2026, 9, 18, 18, 0, 0).unwrap();
    let utc_last = at(10, 0);
    assert_eq!(local_last.with_timezone(&Utc), utc_last);

    let now = utc_last + TimeDelta::seconds(1);
    let from_offset = cadence.next_read_at(
        AgentActivity::Quiet,
        Some(local_last.with_timezone(&Utc)),
        0,
        now,
        false,
    );
    let from_utc = cadence.next_read_at(AgentActivity::Quiet, Some(utc_last), 0, now, false);

    assert_eq!(from_offset, from_utc);
    assert_eq!(from_offset, utc_last + TimeDelta::seconds(300));
}

/// force 为 true 时立刻返回 now，不受最小间隔约束。
#[test]
fn force_returns_now_ignoring_min_interval() {
    let cadence = ReadCadence::new();
    let last = at(10, 0);
    // 距上次读取只过了 1 秒，远小于最小间隔。
    let now = last + TimeDelta::seconds(1);
    let next = cadence.next_read_at(AgentActivity::Quiet, Some(last), 3, now, true);
    assert_eq!(next, now);
}
