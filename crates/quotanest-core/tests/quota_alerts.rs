//! 额度告警与已宣布键的用例。
//!
//! 其中六组是**固定向量**——已宣布键与采样 windowId 的逐字符期望值。
//! 这些键会被 Store 持久化并跨重启比对，所以它们是契约而不是实现细节：
//! 改动这些字面量之前先想清楚已有存档会不会认不出来。

use std::collections::BTreeSet;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use quotanest_core::domain::{
    DEFAULT_QUOTA_THRESHOLDS, QuotaAlertOutcome, quota_alerts, quota_announced_key,
    sample_window_id,
};
use quotanest_protocol::{HudEventKind, QuotaWindow};

/// 固定的观测时间，保证测试不依赖时钟。
fn observed_at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 10, 0, 0).unwrap()
}

/// 固定的重置时间，写成 UTC 便于校验文案。
fn reset_at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 22, 0, 0).unwrap()
}

/// 造一个窗口的便捷函数：只有剩余百分比、重置时间和账号这几项需要在用例里变。
fn window(remaining_pct: f64) -> QuotaWindow {
    QuotaWindow {
        id: "claude:five_hour".to_string(),
        vendor: "claude".to_string(),
        label: "5 小时".to_string(),
        remaining_pct,
        observed_at: observed_at(),
        reset_at: None,
        window_duration: None,
        account_key: None,
        model_family: None,
    }
}

/// 带重置时间的窗口。
fn window_with_reset(remaining_pct: f64, reset: DateTime<Utc>) -> QuotaWindow {
    QuotaWindow {
        reset_at: Some(reset),
        ..window(remaining_pct)
    }
}

/// 带账号标识的窗口（默认带固定重置时间）。
fn window_with_account(remaining_pct: f64, account_key: &str) -> QuotaWindow {
    QuotaWindow {
        account_key: Some(account_key.to_string()),
        ..window_with_reset(remaining_pct, reset_at())
    }
}

/// 用默认阈值调用一次告警计算。
fn alerts(next: &[QuotaWindow], announced: &[&str]) -> QuotaAlertOutcome {
    let announced: BTreeSet<String> = announced.iter().map(|k| k.to_string()).collect();
    quota_alerts(next, &announced, &DEFAULT_QUOTA_THRESHOLDS)
}

/// 把一组字面量键拼成集合，断言 `newly_announced` 时用。
fn keys(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|k| k.to_string()).collect()
}

// --------------------------------------------------------------- 阈值判定

/// 剩余低于阈值时发 quotaLow。
#[test]
fn falling_below_a_threshold_emits_quota_low() {
    let outcome = alerts(&[window_with_reset(12.0, reset_at())], &[]);

    assert_eq!(outcome.events.len(), 1);
    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaLow);
    assert_eq!(outcome.events[0].vendor, "claude");
    assert_eq!(outcome.events[0].at, observed_at());
    assert_eq!(outcome.events[0].title, "5 小时");
}

/// 剩余在阈值之上时不发事件。
#[test]
fn staying_above_the_threshold_emits_nothing() {
    let outcome = alerts(&[window_with_reset(45.0, reset_at())], &[]);

    assert!(outcome.events.is_empty());
    assert!(outcome.newly_announced.is_empty());
}

/// 恰好等于阈值算处于阈值以下。
#[test]
fn landing_exactly_on_the_threshold_counts_as_crossing() {
    let outcome = alerts(&[window_with_reset(20.0, reset_at())], &[]);

    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaLow);
}

/// 剩余 0 发 quotaExhausted 而不是 quotaLow。
#[test]
fn zero_remaining_emits_quota_exhausted() {
    let outcome = alerts(&[window_with_reset(0.0, reset_at())], &[]);

    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaExhausted);
}

/// 调高阈值后，若窗口已经在新阈值以下，下一次读数即使没有下降也发一次。
///
/// 判定只看「本次是否处于阈值或以下」，不看上一次读数：读数不变、阈值一变，
/// 只要这把键没宣布过就发一次；键已并入 announced 后同一阈值不再重发。
#[test]
fn raising_the_threshold_over_the_current_reading_emits_once() {
    let reading = window_with_reset(25.0, reset_at());

    let unchanged = quota_alerts(
        std::slice::from_ref(&reading),
        &BTreeSet::new(),
        &[20.0, 0.0],
    );
    assert!(unchanged.events.is_empty(), "25% 高于阈值 20，不该发");

    let raised = quota_alerts(
        std::slice::from_ref(&reading),
        &BTreeSet::new(),
        &[30.0, 0.0],
    );
    assert_eq!(raised.events.len(), 1);
    assert_eq!(raised.events[0].kind, HudEventKind::QuotaLow);
    assert_eq!(
        raised.newly_announced,
        keys(&["quota:claude:five_hour:30:1789768800000000"])
    );

    let announced: BTreeSet<String> = raised.newly_announced;
    let replayed = quota_alerts(&[reading], &announced, &[30.0, 0.0]);
    assert!(replayed.events.is_empty(), "同一把键已宣布过，不该重发");
}

// ----------------------------------------------------------- 同一周期只发一次

/// 把上一轮的已宣布键传回来后不再重复发。
#[test]
fn replaying_the_announced_keys_suppresses_the_second_alert() {
    let first = alerts(&[window_with_reset(12.0, reset_at())], &[]);

    let announced: Vec<&str> = first.newly_announced.iter().map(|k| k.as_str()).collect();
    let second = alerts(&[window_with_reset(11.0, reset_at())], &announced);

    assert_eq!(first.events.len(), 1);
    assert!(second.events.is_empty());
    assert!(second.newly_announced.is_empty());
}

/// 重置时间变化后同一阈值可以再发。
#[test]
fn a_new_reset_period_allows_the_same_threshold_again() {
    let first = alerts(&[window_with_reset(12.0, reset_at())], &[]);

    let next_period = reset_at() + TimeDelta::hours(5);
    let announced: Vec<&str> = first.newly_announced.iter().map(|k| k.as_str()).collect();
    let second = alerts(&[window_with_reset(12.0, next_period)], &announced);

    assert_eq!(second.events.len(), 1);
    assert_eq!(second.newly_announced.len(), 1);
    assert!(
        second
            .newly_announced
            .intersection(&first.newly_announced)
            .next()
            .is_none()
    );
}

/// 已宣布键的格式为 `quota:<采样 windowId>:<阈值>:<重置时刻的微秒 epoch>`。
#[test]
fn announced_key_has_the_documented_shape() {
    let outcome = alerts(&[window_with_account(12.0, "abc123")], &[]);

    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour@abc123:20:1789768800000000"])
    );
}

/// 没有重置时间时键里用 none 占位。
#[test]
fn announced_key_uses_none_when_there_is_no_reset_time() {
    let outcome = alerts(&[window(12.0)], &[]);

    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour:20:none"])
    );
}

// -------------------------------------------------------- 一次处于多个阈值以下

/// 0 已宣布过（无重置时间）而 20 是新的，仍按剩余 0 发 quotaExhausted。
#[test]
fn an_announced_zero_key_does_not_downgrade_the_event_kind() {
    let outcome = alerts(&[window(0.0)], &["quota:claude:five_hour:0:none"]);

    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaExhausted);
    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour:20:none"])
    );
}

/// 处于阈值以下的都已宣布过时不发事件。
#[test]
fn nothing_is_emitted_when_every_crossed_threshold_was_announced() {
    let outcome = alerts(
        &[window(0.0)],
        &[
            "quota:claude:five_hour:0:none",
            "quota:claude:five_hour:20:none",
        ],
    );

    assert!(outcome.events.is_empty());
    assert!(outcome.newly_announced.is_empty());
}

/// 只发最严重的一条，但两把键都记下。
#[test]
fn only_the_worst_threshold_is_emitted_but_both_keys_are_recorded() {
    let outcome = alerts(&[window_with_reset(0.0, reset_at())], &[]);

    assert_eq!(outcome.events.len(), 1);
    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaExhausted);
    assert_eq!(
        outcome.newly_announced,
        keys(&[
            "quota:claude:five_hour:20:1789768800000000",
            "quota:claude:five_hour:0:1789768800000000",
        ])
    );
}

/// 20 已宣布过时，剩余 0 仍然发 quotaExhausted。
#[test]
fn an_announced_twenty_key_still_lets_zero_emit() {
    let outcome = alerts(
        &[window_with_reset(0.0, reset_at())],
        &["quota:claude:five_hour:20:1789768800000000"],
    );

    assert_eq!(outcome.events[0].kind, HudEventKind::QuotaExhausted);
    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour:0:1789768800000000"])
    );
}

// --------------------------------------------------------------- 事件文案

/// 浮点残差只保留一位小数，舍入后是整数就不带小数点。
#[test]
fn body_rounds_the_percentage_to_one_decimal() {
    let long = alerts(&[window(100.0 / 3.0 - 21.0)], &[]);
    let nearly_whole = alerts(&[window(12.04)], &[]);

    assert_eq!(long.events[0].body.as_deref(), Some("剩余 12.3%"));
    assert_eq!(nearly_whole.events[0].body.as_deref(), Some("剩余 12%"));
}

/// 有重置时间时正文写剩余百分比与 UTC 重置时间。
#[test]
fn body_mentions_the_reset_time_in_utc() {
    let outcome = alerts(&[window_with_reset(12.0, reset_at())], &[]);

    assert_eq!(
        outcome.events[0].body.as_deref(),
        Some("剩余 12%，2026-09-18 22:00 UTC 重置")
    );
}

/// 没有重置时间时正文只写剩余百分比。
#[test]
fn body_omits_the_reset_time_when_unknown() {
    let outcome = alerts(&[window(12.0)], &[]);

    assert_eq!(outcome.events[0].body.as_deref(), Some("剩余 12%"));
}

/// 非整数百分比保留小数。
#[test]
fn body_keeps_the_decimal_for_non_integral_percentages() {
    let outcome = alerts(&[window(12.5)], &[]);

    assert_eq!(outcome.events[0].body.as_deref(), Some("剩余 12.5%"));
}

/// 标题用窗口的展示名。
#[test]
fn title_is_the_window_label() {
    let scoped = QuotaWindow {
        id: "claude:seven_day_opus".to_string(),
        label: "每周 · Opus".to_string(),
        ..window(0.0)
    };
    let outcome = alerts(&[scoped], &[]);

    assert_eq!(outcome.events[0].title, "每周 · Opus");
}

// -------------------------------------------------------- 自定义阈值与多窗口

/// 可以传入自定义阈值，阈值整数化进键。
#[test]
fn custom_thresholds_are_formatted_as_integers_in_the_key() {
    let announced = BTreeSet::new();
    let outcome = quota_alerts(&[window(40.0)], &announced, &[50.0, 10.0]);

    assert_eq!(outcome.events.len(), 1);
    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour:50:none"])
    );
}

/// 非整数阈值在键里保留小数。
#[test]
fn non_integral_thresholds_keep_their_decimals_in_the_key() {
    let announced = BTreeSet::new();
    let outcome = quota_alerts(&[window(2.0)], &announced, &[2.5]);

    assert_eq!(
        outcome.newly_announced,
        keys(&["quota:claude:five_hour:2.5:none"])
    );
}

/// 多个窗口各自独立判断，各发各的。
#[test]
fn each_window_is_judged_independently() {
    let five_hour = window(12.0);
    let seven_day = QuotaWindow {
        id: "claude:seven_day".to_string(),
        label: "每周".to_string(),
        ..window(0.0)
    };
    let opus = QuotaWindow {
        id: "claude:seven_day_opus".to_string(),
        label: "每周 · Opus".to_string(),
        ..window(88.0)
    };
    let outcome = alerts(&[five_hour, seven_day, opus], &[]);

    let titles: Vec<&str> = outcome.events.iter().map(|e| e.title.as_str()).collect();
    assert_eq!(titles, ["5 小时", "每周"]);
    let kinds: Vec<HudEventKind> = outcome.events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [HudEventKind::QuotaLow, HudEventKind::QuotaExhausted]
    );
}

/// next 为空时不发事件。
#[test]
fn an_empty_next_reading_emits_nothing() {
    let outcome = alerts(&[], &[]);

    assert!(outcome.events.is_empty());
    assert!(outcome.newly_announced.is_empty());
}

// ------------------------------- 跨实现固定向量（契约第六点六节第 4 条）

/// 契约向量：有账号的窗口，采样 windowId 为 `<窗口 id>@<accountKey>`。
/// 直接钉住 [`sample_window_id`]——告警拼键与归一化产采样共用它这一个实现。
#[test]
fn contract_vector_sample_window_id_with_account() {
    assert_eq!(
        sample_window_id("claude:five_hour", Some("3f9a1c7e5b2d48a6")),
        "claude:five_hour@3f9a1c7e5b2d48a6"
    );

    // 同一个字符串也是已宣布键的第二段。
    let window = QuotaWindow {
        account_key: Some("3f9a1c7e5b2d48a6".to_string()),
        reset_at: Some(Utc.with_ymd_and_hms(2026, 9, 19, 8, 0, 0).unwrap()),
        ..window(12.0)
    };
    assert!(
        quota_announced_key(&window, 20.0).starts_with("quota:claude:five_hour@3f9a1c7e5b2d48a6:")
    );
}

/// 契约向量：阈值 20、重置时间 2026-09-19T08:00:00Z。
#[test]
fn contract_vector_key_threshold_twenty() {
    let window = QuotaWindow {
        account_key: Some("3f9a1c7e5b2d48a6".to_string()),
        reset_at: Some(Utc.with_ymd_and_hms(2026, 9, 19, 8, 0, 0).unwrap()),
        ..window(12.0)
    };

    assert_eq!(
        quota_announced_key(&window, 20.0),
        "quota:claude:five_hour@3f9a1c7e5b2d48a6:20:1789804800000000"
    );
}

/// 契约向量：阈值 0 打成 `0` 而不是 `0.0`。
#[test]
fn contract_vector_key_threshold_zero() {
    let window = QuotaWindow {
        account_key: Some("3f9a1c7e5b2d48a6".to_string()),
        reset_at: Some(Utc.with_ymd_and_hms(2026, 9, 19, 8, 0, 0).unwrap()),
        ..window(12.0)
    };

    assert_eq!(
        quota_announced_key(&window, 0.0),
        "quota:claude:five_hour@3f9a1c7e5b2d48a6:0:1789804800000000"
    );
}

/// 契约向量：阈值 12.5 保留小数。
#[test]
fn contract_vector_key_threshold_twelve_point_five() {
    let window = QuotaWindow {
        account_key: Some("3f9a1c7e5b2d48a6".to_string()),
        reset_at: Some(Utc.with_ymd_and_hms(2026, 9, 19, 8, 0, 0).unwrap()),
        ..window(12.0)
    };

    assert_eq!(
        quota_announced_key(&window, 12.5),
        "quota:claude:five_hour@3f9a1c7e5b2d48a6:12.5:1789804800000000"
    );
}

/// 负零阈值打成 `0` 而不是 `-0`——契约六点六第 4 条点名的唯一一处已知分歧。
///
/// 这是 `format_number` 那条整数分支唯一的实效：`Display` 对 `20.0` 本来就打 `20`，
/// 只有 `-0.0` 会打成 `-0`，而整数分支把它写成 `0`。键会被持久化，
/// 差一个负号就等于换了一把键、告警重发一遍。
#[test]
fn negative_zero_threshold_is_formatted_as_plain_zero() {
    let window = window(0.0);

    assert_eq!(
        quota_announced_key(&window, -0.0),
        "quota:claude:five_hour:0:none"
    );
    // 与正零拼出同一把键：`-0.0 == 0.0`，本就该是同一个阈值。
    assert_eq!(
        quota_announced_key(&window, -0.0),
        quota_announced_key(&window, 0.0)
    );
}

/// 契约向量：无账号的窗口，采样 windowId 就是窗口 id，不带 `@` 后缀。
#[test]
fn contract_vector_sample_window_id_without_account() {
    assert_eq!(sample_window_id("codex:primary", None), "codex:primary");

    let window = QuotaWindow {
        id: "codex:primary".to_string(),
        vendor: "codex".to_string(),
        ..window(12.0)
    };
    assert!(quota_announced_key(&window, 20.0).starts_with("quota:codex:primary:"));
}

/// 契约向量：无账号、无重置时间 → `quota:codex:primary:20:none`。
#[test]
fn contract_vector_key_without_account_and_reset() {
    let window = QuotaWindow {
        id: "codex:primary".to_string(),
        vendor: "codex".to_string(),
        ..window(12.0)
    };

    assert_eq!(
        quota_announced_key(&window, 20.0),
        "quota:codex:primary:20:none"
    );
}

/// 公开的拼键函数与 [`quota_alerts`] 内部拼法必须是同一个：
/// Store 裁剪已宣布集合时按它拼键，拼歪了会把还该留着的键裁掉。
#[test]
fn public_key_helper_matches_the_keys_emitted_by_quota_alerts() {
    let next = window_with_reset(0.0, reset_at());
    let outcome = alerts(std::slice::from_ref(&next), &[]);

    let expected: BTreeSet<String> = DEFAULT_QUOTA_THRESHOLDS
        .iter()
        .map(|&threshold| quota_announced_key(&next, threshold))
        .collect();
    assert_eq!(outcome.newly_announced, expected);
}

/// 默认阈值就是 20 与 0，顺序也一样（决定了「最严重」的挑选逻辑走得到）。
#[test]
fn default_thresholds_are_twenty_and_zero() {
    assert_eq!(DEFAULT_QUOTA_THRESHOLDS, [20.0, 0.0]);
}

// ------------------------------------------- 回归：旧键带微秒，不能认不出

/// 真实存档里的重置时间：天然带微秒，因此写成六位小数。
fn reset_at_with_micros() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 19, 11, 20, 0).unwrap() + TimeDelta::microseconds(45_940)
}

/// 回归：重置时刻精确到微秒地进键，一个数位都不能差。
///
/// 钉的是一个真出过的缺陷——键里的时刻一度是 `datetime::format` 的输出，
/// 写死毫秒三位就拼出 `…:2026-09-19T11:20:00.045Z`，与存档里的六位对不上，
/// 已发过的告警于是重发。2026-09-20 把时刻改成微秒 epoch 整数之后，
/// 「少三位」这种失败形态从根上消失了，但**微秒必须参与键**这条约束照旧。
#[test]
fn announced_key_keeps_microseconds() {
    let window = QuotaWindow {
        id: "five_hour".to_string(),
        account_key: Some("61ce3c".to_string()),
        ..window_with_reset(12.0, reset_at_with_micros())
    };

    assert_eq!(
        quota_announced_key(&window, 20.0),
        "quota:five_hour@61ce3c:20:1789816800045940"
    );
    assert_eq!(
        quota_announced_key(&window, 12.5),
        "quota:five_hour@61ce3c:12.5:1789816800045940"
    );
}

/// 回归：微秒被抹掉就必须是另一把键。
///
/// 上一条钉的是「这个时刻拼出这把键」，这一条钉的是**区分度**：把同一个时刻
/// 截到毫秒，键必须跟着变。两条合起来才挡得住「悄悄降精度」这类改动——
/// 只钉字面量的话，把微秒整个从键里拿掉也照样能通过（改一次期望值即可）。
#[test]
fn announced_key_changes_when_microseconds_are_dropped() {
    let precise = QuotaWindow {
        id: "five_hour".to_string(),
        account_key: Some("61ce3c".to_string()),
        ..window_with_reset(12.0, reset_at_with_micros())
    };
    let truncated_to_millis = QuotaWindow {
        reset_at: Some(
            Utc.with_ymd_and_hms(2026, 9, 19, 11, 20, 0).unwrap() + TimeDelta::milliseconds(45),
        ),
        ..precise.clone()
    };

    assert_ne!(
        quota_announced_key(&precise, 20.0),
        quota_announced_key(&truncated_to_millis, 20.0),
        "微秒被抹掉之后键没变，区分度丢了"
    );
}

/// **键里的时刻必须是纯整数，不许出现格式化过的时间字符串。**
///
/// 这是一条结构性护栏，不是形状断言。当初那条「微秒为 0 写三位、否则写六位」
/// 的怪规则，来路就是**有人把面向人的 `datetime::format` 输出当成了身份标识**：
/// 一个本该只管「怎么打印好看」的函数，从此背上了持久化契约，改不动了。
///
/// 只钉字面量挡不住它重新长回来——照着新期望值改一行就过了。所以这里钉的是
/// 「最后一段是十进制整数或 `none`」这个**性质**：谁要是再把格式化字符串塞进键，
/// 这条会立刻红。
#[test]
fn announced_key_period_is_an_integer_never_a_formatted_timestamp() {
    let with_reset = QuotaWindow {
        id: "five_hour".to_string(),
        account_key: Some("61ce3c".to_string()),
        ..window_with_reset(12.0, reset_at_with_micros())
    };
    let without_reset = QuotaWindow {
        reset_at: None,
        ..with_reset.clone()
    };

    for window in [&with_reset, &without_reset] {
        let key = quota_announced_key(window, 20.0);
        let period = key.rsplit_once(':').expect("键至少有三个冒号").1;
        assert!(
            period == "none" || period.bytes().all(|b| b.is_ascii_digit() || b == b'-'),
            "键的时刻段不是整数：{key}"
        );
        // 这三个字符是 ISO 8601 时间串的特征，出现即说明格式化又溜回来了。
        assert!(
            !period.contains('T') && !period.contains('.') && !period.contains('Z'),
            "键的时刻段带上了格式化痕迹：{key}"
        );
    }
}

/// 回归：存档里已有的旧键必须挡住重发。
///
/// 把两把旧键当作已宣布集合传回来，告警计算应当一条事件都不发、一把新键都不记。
#[test]
fn existing_keys_with_microseconds_suppress_a_repeat_alert() {
    let next = QuotaWindow {
        id: "five_hour".to_string(),
        account_key: Some("61ce3c".to_string()),
        ..window_with_reset(0.0, reset_at_with_micros())
    };
    let announced = keys(&[
        "quota:five_hour@61ce3c:20:1789816800045940",
        "quota:five_hour@61ce3c:0:1789816800045940",
    ]);

    let outcome = quota_alerts(&[next], &announced, &DEFAULT_QUOTA_THRESHOLDS);

    assert!(
        outcome.events.is_empty(),
        "旧键应挡住重发：{:?}",
        outcome.events
    );
    assert!(outcome.newly_announced.is_empty());
}

#[test]
fn shared_warning_threshold_contract() {
    let cases: serde_json::Value = serde_json::from_str(include_str!(
        "../../../protocol/fixtures/warning-thresholds.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let rule = case["rule"].as_object().map(|rule| {
            rule["enabled"]
                .as_bool()
                .unwrap()
                .then(|| rule["percent"].as_u64().unwrap() as u8)
        });
        let fallback: Vec<f64> = serde_json::from_value(case["fallback"].clone()).unwrap();
        let expected: Vec<f64> = serde_json::from_value(case["expected"].clone()).unwrap();
        assert_eq!(
            quotanest_core::domain::quota_alerts::resolve_warning_thresholds(rule, &fallback),
            expected
        );
    }
}
