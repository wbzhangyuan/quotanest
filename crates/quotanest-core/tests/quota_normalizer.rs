//! 额度归一化的用例。
//!
//! 其中六组是**跨实现固定向量**（五组 HMAC、两条采样 windowId）：这些摘要进持久化的
//! 键，别的实现要能算出同一个值，所以期望值逐字符钉死，不是随手写的。

use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
use quotanest_core::domain::{
    NormalizedQuota, QuotaReading, QuotaScope, RawWindow, account_key_hmac, normalize_quota,
};
use quotanest_protocol::AccountInfo;

/// 固定的观测时间，保证测试不依赖时钟。
fn observed_at() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 10, 0, 0).unwrap()
}

/// 造一次读数的便捷函数，默认观测时间固定。
fn reading(windows: Vec<RawWindow>) -> QuotaReading {
    QuotaReading {
        observed_at: observed_at(),
        windows,
        plan: None,
        account_id: None,
        account_email: None,
    }
}

/// 带账号标识的读数。
fn reading_with_account(windows: Vec<RawWindow>, account_id: &str) -> QuotaReading {
    QuotaReading {
        account_id: Some(account_id.to_string()),
        ..reading(windows)
    }
}

/// 只有 id 与已用百分比的窗口。
fn raw(id: &str, used_percent: f64) -> RawWindow {
    RawWindow::new(id, used_percent)
}

/// 带窗口长度的窗口。
fn raw_with_duration(id: &str, used_percent: f64, duration: TimeDelta) -> RawWindow {
    RawWindow {
        window_duration: Some(duration),
        ..RawWindow::new(id, used_percent)
    }
}

/// 归一化后窗口 id 的列表，断言排序时用。
fn window_ids(result: &NormalizedQuota) -> Vec<&str> {
    result.windows.iter().map(|w| w.id.as_str()).collect()
}

/// 归一化后采样 windowId 的列表。
fn sample_ids(result: &NormalizedQuota) -> Vec<&str> {
    result
        .samples
        .iter()
        .map(|s| s.window_id.as_str())
        .collect()
}

// ------------------------------------------------------- 剩余百分比的夹取

/// usedPercent 为 NaN 的窗口整条丢弃，不出采样，别的窗口不受影响。
/// Rust 特有的雷区：NaN 的比较全为 false，夹取拦不住，必须显式 `is_nan()` 丢弃。
#[test]
fn nan_used_percent_drops_the_whole_window() {
    let result = normalize_quota(
        "claude",
        &reading(vec![raw("five_hour", f64::NAN), raw("seven_day", 10.0)]),
        "s",
    );

    assert_eq!(window_ids(&result), ["claude:seven_day"]);
    assert_eq!(sample_ids(&result), ["claude:seven_day"]);
    assert_eq!(result.windows[0].remaining_pct, 90.0);
}

/// 普通值就是 100 减已用。
#[test]
fn plain_value_is_one_hundred_minus_used() {
    let result = normalize_quota("claude", &reading(vec![raw("five_hour", 37.5)]), "s");

    assert_eq!(result.windows[0].remaining_pct, 62.5);
}

/// 已用超过 100 时夹到下界 0。
#[test]
fn used_over_one_hundred_clamps_to_zero() {
    let result = normalize_quota("claude", &reading(vec![raw("five_hour", 140.0)]), "s");

    assert_eq!(result.windows[0].remaining_pct, 0.0);
}

/// 已用为负时夹到上界 100。
#[test]
fn negative_used_clamps_to_one_hundred() {
    let result = normalize_quota("claude", &reading(vec![raw("five_hour", -20.0)]), "s");

    assert_eq!(result.windows[0].remaining_pct, 100.0);
}

/// 恰好落在边界上不被改动。
#[test]
fn exact_boundaries_are_untouched() {
    let result = normalize_quota(
        "claude",
        &reading(vec![raw("a", 0.0), raw("b", 100.0)]),
        "s",
    );

    let remaining: Vec<f64> = result.windows.iter().map(|w| w.remaining_pct).collect();
    assert_eq!(remaining, [100.0, 0.0]);
}

/// 边界：无穷大**不**像 NaN 那样整条丢弃，而是被夹住
/// （`+∞` 已用 → 剩余 0，`-∞` 已用 → 剩余 100）。只有 NaN 整条丢。
#[test]
fn infinite_used_percent_is_clamped_not_dropped() {
    let result = normalize_quota(
        "claude",
        &reading(vec![
            raw("plus_inf", f64::INFINITY),
            raw("minus_inf", f64::NEG_INFINITY),
        ]),
        "s",
    );

    assert_eq!(result.windows.len(), 2);
    let by_id = |id: &str| {
        result
            .windows
            .iter()
            .find(|w| w.id == id)
            .unwrap()
            .remaining_pct
    };
    assert_eq!(by_id("claude:plus_inf"), 0.0);
    assert_eq!(by_id("claude:minus_inf"), 100.0);
}

// ------------------------------------------------------- 窗口 id 与展示名

/// 不足一天且不是整小时、或不足一小时的窗口展示成 N 分钟，非整天展示成 N 小时。
#[test]
fn duration_labels_never_collide() {
    let label_of = |duration: TimeDelta| {
        normalize_quota(
            "claude",
            &reading(vec![raw_with_duration("w", 10.0, duration)]),
            "s",
        )
        .windows[0]
            .label
            .clone()
    };

    // 展示名同时是告警标题：36 小时不能和 1 天撞名，90 分钟不能和 1 小时撞名。
    assert_eq!(label_of(TimeDelta::minutes(30)), "30 分钟");
    assert_eq!(label_of(TimeDelta::minutes(90)), "90 分钟");
    assert_eq!(label_of(TimeDelta::hours(1)), "1 小时");
    assert_eq!(label_of(TimeDelta::hours(36)), "36 小时");
    assert_eq!(label_of(TimeDelta::days(1)), "1 天");
    assert_eq!(label_of(TimeDelta::days(30)), "30 天");
}

/// id 为 `<vendor>:<adapter 窗口 id>`，换账号不变。
#[test]
fn window_id_is_vendor_prefixed_and_account_independent() {
    let without_account = normalize_quota("claude", &reading(vec![raw("five_hour", 10.0)]), "s");
    let with_account = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "user@example.com"),
        "s",
    );

    assert_eq!(without_account.windows[0].id, "claude:five_hour");
    assert_eq!(with_account.windows[0].id, "claude:five_hour");
}

/// 短于一天的窗口展示成 N 小时。
#[test]
fn under_a_day_is_labelled_in_hours() {
    let result = normalize_quota(
        "claude",
        &reading(vec![raw_with_duration(
            "five_hour",
            10.0,
            TimeDelta::hours(5),
        )]),
        "s",
    );

    assert_eq!(result.windows[0].label, "5 小时");
}

/// 恰好 7 天的窗口展示成每周。
#[test]
fn exactly_seven_days_is_this_week() {
    let result = normalize_quota(
        "claude",
        &reading(vec![raw_with_duration(
            "seven_day",
            10.0,
            TimeDelta::days(7),
        )]),
        "s",
    );

    assert_eq!(result.windows[0].label, "每周");
}

/// 其他时长展示成 N 天。
#[test]
fn other_durations_are_labelled_in_days() {
    let result = normalize_quota(
        "codex",
        &reading(vec![raw_with_duration(
            "monthly",
            10.0,
            TimeDelta::days(30),
        )]),
        "s",
    );

    assert_eq!(result.windows[0].label, "30 天");
}

/// 没有时长时退回用 adapter 的窗口 id 原样展示。
#[test]
fn missing_duration_falls_back_to_adapter_window_id() {
    let result = normalize_quota("codex", &reading(vec![raw("primary", 10.0)]), "s");

    assert_eq!(result.windows[0].label, "primary");
}

/// 限定模型的窗口在展示名后追加模型名。
#[test]
fn model_scoped_window_appends_model_name() {
    let window = RawWindow {
        scope: QuotaScope::model("opus", Some("Opus".to_string())),
        ..raw_with_duration("seven_day_opus", 10.0, TimeDelta::days(7))
    };
    let result = normalize_quota("claude", &reading(vec![window]), "s");

    assert_eq!(result.windows[0].label, "每周 · Opus");
    assert_eq!(result.windows[0].model_family.as_deref(), Some("opus"));
}

/// 模型没有展示名时退回用家族小写名。
#[test]
fn model_without_display_name_falls_back_to_family() {
    let window = RawWindow {
        scope: QuotaScope::model("opus", None),
        ..raw_with_duration("seven_day_opus", 10.0, TimeDelta::days(7))
    };
    let result = normalize_quota("claude", &reading(vec![window]), "s");

    assert_eq!(result.windows[0].label, "每周 · opus");
}

/// 全部模型的窗口 modelFamily 为 null。
#[test]
fn all_models_window_has_no_model_family() {
    let result = normalize_quota("claude", &reading(vec![raw("five_hour", 10.0)]), "s");

    assert!(result.windows[0].model_family.is_none());
}

// ------------------------------------------------------------------- 排序

/// 先全部模型的窗口再按模型的窗口，同组内时长升序。
#[test]
fn all_models_sort_before_model_scoped_then_by_duration() {
    let opus = RawWindow {
        scope: QuotaScope::model("opus", Some("Opus".to_string())),
        ..raw_with_duration("seven_day_opus", 10.0, TimeDelta::days(7))
    };
    let result = normalize_quota(
        "claude",
        &reading(vec![
            opus,
            raw_with_duration("seven_day", 10.0, TimeDelta::days(7)),
            raw_with_duration("five_hour", 10.0, TimeDelta::hours(5)),
        ]),
        "s",
    );

    assert_eq!(
        window_ids(&result),
        [
            "claude:five_hour",
            "claude:seven_day",
            "claude:seven_day_opus"
        ]
    );
}

/// 作用域这一维压过时长——**判别性**用例，两维故意给出相反的期望。
///
/// 上面那条用的三个窗口是 5h 全模型 / 7d 全模型 / 7d opus，
/// 把作用域维去掉后「时长升序 + id 字典序」恰好给出同一个顺序，断言区分不了，
/// 于是排序第一维没有任何用例守着。这里换成「模型限定的 5 小时 + 全模型的 7 天」：
/// 按作用域应是 7d 在前，按时长应是 5h 在前，只有作用域维真的生效才能得到下面的顺序。
#[test]
fn scope_outranks_duration_when_the_two_disagree() {
    let opus_five_hour = RawWindow {
        scope: QuotaScope::model("opus", Some("Opus".to_string())),
        ..raw_with_duration("five_hour_opus", 10.0, TimeDelta::hours(5))
    };
    let result = normalize_quota(
        "claude",
        &reading(vec![
            opus_five_hour,
            raw_with_duration("seven_day", 10.0, TimeDelta::days(7)),
        ]),
        "s",
    );

    assert_eq!(
        window_ids(&result),
        ["claude:seven_day", "claude:five_hour_opus"]
    );
}

/// 没有时长的窗口排在同组最后。
#[test]
fn window_without_duration_sinks_to_the_end_of_its_group() {
    let result = normalize_quota(
        "codex",
        &reading(vec![
            raw("unknown", 10.0),
            raw_with_duration("weekly", 10.0, TimeDelta::days(7)),
        ]),
        "s",
    );

    assert_eq!(window_ids(&result), ["codex:weekly", "codex:unknown"]);
}

/// 时长与作用域都相同时按 id 字典序，排序结果稳定。
#[test]
fn equal_duration_and_scope_sort_by_id_and_stay_stable() {
    let windows = || {
        vec![
            raw_with_duration("c", 10.0, TimeDelta::hours(5)),
            raw_with_duration("a", 10.0, TimeDelta::hours(5)),
            raw_with_duration("b", 10.0, TimeDelta::hours(5)),
        ]
    };

    let first = normalize_quota("v", &reading(windows()), "s");
    let second = normalize_quota("v", &reading(windows()), "s");

    assert_eq!(window_ids(&first), ["v:a", "v:b", "v:c"]);
    assert_eq!(window_ids(&second), window_ids(&first));
}

// --------------------------------------------------------- accountKey 的 HMAC

/// 同一密钥同一账号得到稳定的十六进制摘要。
#[test]
fn same_secret_and_account_give_a_stable_hex_digest() {
    let first = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "server-secret",
    );
    let second = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "server-secret",
    );

    let key = first.windows[0].account_key.clone().unwrap();
    assert_eq!(key, account_key_hmac("server-secret", "acct-1"));
    assert_eq!(Some(&key), second.windows[0].account_key.as_ref());
    // 小写十六进制，SHA-256 长度。
    assert_eq!(key.len(), 64);
    assert!(
        key.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    );
}

/// 换密钥后同一账号的 accountKey 不同。
#[test]
fn different_secret_gives_a_different_account_key() {
    let a = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "secret-a",
    );
    let b = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "secret-b",
    );

    assert_ne!(a.windows[0].account_key, b.windows[0].account_key);
}

/// 原始账号标识不出现在任何出口字段里。
/// 用 `Debug` 输出整份产物，在里面找原始标识。
#[test]
fn raw_account_id_never_reaches_any_exported_field() {
    let input = QuotaReading {
        plan: Some("max_5x".to_string()),
        ..reading_with_account(vec![raw("five_hour", 10.0)], "user@example.com")
    };
    let result = normalize_quota("claude", &input, "s");

    let dumped = format!("{result:?}");
    assert!(!dumped.contains("user@example.com"));
    assert!(!result.account.unwrap().key.contains("@example.com"));
}

// -------------------------------------------- 跨实现固定向量（契约第六点五节）

/// 契约向量 1：普通密钥 + 邮箱形状的账号标识。期望值由两套独立实现各算一遍取得。
#[test]
fn hmac_vector_plain_secret_and_email() {
    assert_eq!(
        account_key_hmac("quotanest-test-secret", "user@example.com"),
        "494de2a118974ac011c2524975c80eefc2bdd2e1dd24fdc72c037eafd7f80c98"
    );
}

/// 契约向量 2：空消息。边界用例——归一化本身会把空账号标识当成「没有账号」，
/// 走不到这一层，所以只能直接钉住 HMAC。
#[test]
fn hmac_vector_empty_value() {
    assert_eq!(
        account_key_hmac("quotanest-test-secret", ""),
        "4140f4adfb54d64e785406df7f036c48e76114e31deaf131d61ecc57cafe64ce"
    );
}

/// 契约向量 3：空密钥。验 HMAC 对零长度密钥的处理。
#[test]
fn hmac_vector_empty_secret() {
    assert_eq!(
        account_key_hmac("", "abc"),
        "fd7adb152c05ef80dccf50a1fa4c05d5a3ec6da95575fc312ae7c5d091836351"
    );
}

/// 契约向量 4：密钥与消息都是中文。验「按 UTF-8 编码」，不是别的编码。
#[test]
fn hmac_vector_chinese_is_encoded_as_utf8() {
    assert_eq!(
        account_key_hmac("密钥", "账号-标识-中文"),
        "0eddfe357f7ed59ccffd79a875cff9d486d034e13d9a4339548c68d97b52db76"
    );
}

/// 契约向量 5：十六进制形状的密钥（注意是**按字面量的 UTF-8 字节**当密钥，不是解码成二进制）。
#[test]
fn hmac_vector_hex_looking_secret() {
    assert_eq!(
        account_key_hmac("0123456789abcdef0123456789abcdef", "acct_01H9XYZ"),
        "6ce49b07522fd565b93122fd59295de856b67862aac8dc2e396d05e7af2ce28c"
    );
}

/// 契约第六点六节第 4 条的两条采样 windowId 向量，这里经 `normalize_quota` 实跑验证：
/// 有账号时 `<窗口 id>@<accountKey>`，无账号时就是窗口 id。
#[test]
fn sample_window_id_matches_the_contract_vectors() {
    let with_account = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "s",
    );
    let account_key = with_account.windows[0].account_key.clone().unwrap();
    assert_eq!(
        sample_ids(&with_account),
        [format!("claude:five_hour@{account_key}")]
    );

    let without_account = normalize_quota("codex", &reading(vec![raw("primary", 10.0)]), "s");
    assert_eq!(sample_ids(&without_account), ["codex:primary"]);
}

// ----------------------------------------------------------------- 换账号

/// 窗口 id 不变，accountKey 与采样 windowId 都变。
#[test]
fn switching_account_keeps_window_id_but_changes_sample_id() {
    let before = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-1"),
        "s",
    );
    let after = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 10.0)], "acct-2"),
        "s",
    );

    assert_eq!(after.windows[0].id, before.windows[0].id);
    assert_ne!(after.windows[0].account_key, before.windows[0].account_key);
    assert_ne!(after.samples[0].window_id, before.samples[0].window_id);
    assert_eq!(
        after.samples[0].window_id,
        format!(
            "claude:five_hour@{}",
            after.windows[0].account_key.as_deref().unwrap()
        )
    );
}

// ----------------------------------------------------------------- 采样点

/// 有账号时采样 windowId 带 @accountKey 后缀。
#[test]
fn sample_window_id_carries_the_account_suffix() {
    let result = normalize_quota(
        "claude",
        &reading_with_account(vec![raw("five_hour", 25.0)], "acct-1"),
        "s",
    );

    assert_eq!(
        sample_ids(&result),
        [format!(
            "claude:five_hour@{}",
            account_key_hmac("s", "acct-1")
        )]
    );
}

/// 没有账号时采样 windowId 无后缀，account 为 null。
#[test]
fn sample_window_id_has_no_suffix_without_an_account() {
    let result = normalize_quota("claude", &reading(vec![raw("five_hour", 25.0)]), "s");

    assert_eq!(sample_ids(&result), ["claude:five_hour"]);
    assert!(result.windows[0].account_key.is_none());
    assert!(result.account.is_none());
}

/// 每个窗口一条采样，顺序与窗口一致，字段对齐。
#[test]
fn every_window_gets_one_sample_in_the_same_order() {
    let reset = Utc.with_ymd_and_hms(2026, 9, 18, 15, 0, 0).unwrap();
    let five_hour = RawWindow {
        resets_at: Some(reset),
        ..raw_with_duration("five_hour", 10.0, TimeDelta::hours(5))
    };
    let result = normalize_quota(
        "claude",
        &reading(vec![
            raw_with_duration("seven_day", 40.0, TimeDelta::days(7)),
            five_hour,
        ]),
        "s",
    );

    assert_eq!(result.samples.len(), 2);
    assert_eq!(sample_ids(&result), window_ids(&result));
    assert_eq!(result.samples[0].remaining_pct, 90.0);
    assert_eq!(result.samples[0].reset_at, Some(reset));
    assert_eq!(result.samples[0].vendor, "claude");
}

// ------------------------------------------------------------ 时间与 UTC 约定

/// observedAt 与 resetAt 一律转成 UTC。
/// Rust 的 `DateTime<Utc>` 从类型上就不可能是本地时间，这条退化成
/// 「带偏移量的输入转成 UTC 后与等价 UTC 输入结果相同」，保留这条语义的痕迹。
#[test]
fn observed_at_and_reset_at_are_always_utc() {
    let offset = FixedOffset::east_opt(8 * 3600).unwrap();
    let local_observed = offset.with_ymd_and_hms(2026, 9, 18, 18, 30, 0).unwrap();
    let local_reset = offset.with_ymd_and_hms(2026, 9, 18, 23, 30, 0).unwrap();

    let input = QuotaReading {
        observed_at: local_observed.with_timezone(&Utc),
        windows: vec![RawWindow {
            resets_at: Some(local_reset.with_timezone(&Utc)),
            ..raw("five_hour", 10.0)
        }],
        plan: None,
        account_id: None,
        account_email: None,
    };
    let result = normalize_quota("claude", &input, "s");

    let window = &result.windows[0];
    assert_eq!(
        window.observed_at,
        Utc.with_ymd_and_hms(2026, 9, 18, 10, 30, 0).unwrap()
    );
    assert_eq!(
        window.reset_at,
        Some(Utc.with_ymd_and_hms(2026, 9, 18, 15, 30, 0).unwrap())
    );
}

/// windowDuration 原样透传。
#[test]
fn window_duration_passes_through_unchanged() {
    let result = normalize_quota(
        "claude",
        &reading(vec![raw_with_duration(
            "five_hour",
            10.0,
            TimeDelta::hours(5),
        )]),
        "s",
    );

    assert_eq!(result.windows[0].window_duration, Some(TimeDelta::hours(5)));
}

// ------------------------------------------------------------ AccountInfo 出口

/// accountId 为空串时视为没有账号：无 account，采样 windowId 不带后缀。
#[test]
fn empty_account_id_counts_as_no_account() {
    let input = QuotaReading {
        plan: Some("max_5x".to_string()),
        ..reading_with_account(vec![raw("five_hour", 10.0)], "")
    };
    let result = normalize_quota("claude", &input, "s");

    assert!(result.account.is_none());
    assert!(result.windows[0].account_key.is_none());
    assert_eq!(sample_ids(&result), ["claude:five_hour"]);
}

/// 空账号标识的三档边界：`None` 与空串都收敛成「没有账号」，纯空白串**是**账号。
///
/// 判断写在归一化里（`None | Some("")`），不在 `sample_window_id` 里：那个函数不做这个
/// 判断，`sample_window_id("w", Some(""))` 给的是 `w@`，与 `None` 的 `w` 不是一回事。
/// 漏掉空串那一支的后果是连锁的：空串会被 HMAC 成一个合法摘要，报告里凭空多出一个账号，
/// 采样 id 从 `codex:primary` 变成 `codex:primary@<摘要>`，告警的已宣布键跟着变，
/// 存档里已有的旧键就此认不出来，已经发过的告警会重发一遍。
///
/// 第三档判的是「是不是空串」而不是「trim 之后是不是空」，所以 `"  "` 算账号。
/// 下面那个摘要是实测取得的固定向量，不是推算出来的。
#[test]
fn blank_account_id_boundary_has_three_tiers() {
    let key_of = |account_id: Option<&str>| {
        let input = QuotaReading {
            account_id: account_id.map(|id| id.to_string()),
            ..reading(vec![raw("primary", 10.0)])
        };
        let result = normalize_quota("codex", &input, "s");
        (
            result.windows[0].account_key.clone(),
            result.samples[0].window_id.clone(),
            result.account.is_some(),
        )
    };

    // None：没有账号。
    let (key, sample_id, has_account) = key_of(None);
    assert!(key.is_none());
    assert_eq!(sample_id, "codex:primary");
    assert!(!has_account);

    // 空串：同样是「没有账号」，不能 HMAC 成一个凭空的账号。
    let (key, sample_id, has_account) = key_of(Some(""));
    assert!(key.is_none());
    assert_eq!(sample_id, "codex:primary");
    assert!(!has_account);

    // 纯空白串是账号：判的是空串，不是 trim 之后为空。
    let (key, sample_id, has_account) = key_of(Some("  "));
    assert_eq!(
        key.as_deref(),
        Some("447bc837c9a9518a072d34567b46357a69e7d4a0522492b0317af3616e93d071")
    );
    assert_eq!(
        sample_id,
        "codex:primary@447bc837c9a9518a072d34567b46357a69e7d4a0522492b0317af3616e93d071"
    );
    assert!(has_account);
}

/// 有账号时透传 vendor、plan 与观测时间，isCurrent 恒为 true。
#[test]
fn account_info_carries_vendor_plan_and_observed_at() {
    let input = QuotaReading {
        plan: Some("max_5x".to_string()),
        ..reading_with_account(vec![raw("five_hour", 10.0)], "acct-1")
    };
    let result = normalize_quota("claude", &input, "s");

    assert_eq!(
        result.account,
        Some(AccountInfo {
            vendor: "claude".to_string(),
            key: account_key_hmac("s", "acct-1"),
            plan: Some("max_5x".to_string()),
            email: None,
            observed_at: observed_at(),
            is_current: true,
        })
    );
}

/// 邮箱原样出口：不做 HMAC、不改大小写，与 key 互不影响。
#[test]
fn account_email_passes_through_untouched() {
    let input = QuotaReading {
        account_email: Some("Alice@Example.COM".to_string()),
        ..reading_with_account(vec![raw("five_hour", 10.0)], "acct-1")
    };
    let result = normalize_quota("claude", &input, "s");

    let account = result.account.expect("有账号标识就有账号");
    assert_eq!(account.email.as_deref(), Some("Alice@Example.COM"));
    assert_eq!(account.key, account_key_hmac("s", "acct-1"));
    assert_ne!(
        account.email.as_deref(),
        Some(account_key_hmac("s", "Alice@Example.COM").as_str()),
        "邮箱不许被 HMAC"
    );
}

/// 读数里没有邮箱时出口也没有。
#[test]
fn account_email_is_none_when_the_reading_has_none() {
    let input = reading_with_account(vec![raw("five_hour", 10.0)], "acct-1");
    let result = normalize_quota("claude", &input, "s");

    assert_eq!(result.account.expect("有账号").email, None);
}

/// 有套餐但没有账号标识时套餐随之丢失。
#[test]
fn plan_is_dropped_when_there_is_no_account_id() {
    let input = QuotaReading {
        plan: Some("max_5x".to_string()),
        ..reading(vec![raw("five_hour", 10.0)])
    };
    let result = normalize_quota("claude", &input, "s");

    assert!(result.account.is_none());
}

// ------------------------------------------------------------- 纯函数性质

/// 同输入同输出，结果按值相等。
/// `NormalizedQuota` 带 `f64` 字段不能 `derive(Hash)`，所以只比结构相等。
#[test]
fn same_input_gives_an_equal_result() {
    let input = QuotaReading {
        plan: Some("max_5x".to_string()),
        ..reading_with_account(
            vec![
                raw_with_duration("five_hour", 10.0, TimeDelta::hours(5)),
                raw_with_duration("seven_day", 20.0, TimeDelta::days(7)),
            ],
            "acct-1",
        )
    };

    let a = normalize_quota("claude", &input, "s");
    let b = normalize_quota("claude", &input, "s");

    assert_eq!(a, b);
}

/// 空读数产出空结果。
#[test]
fn empty_reading_gives_an_empty_result() {
    let result = normalize_quota("claude", &reading(Vec::new()), "s");

    assert!(result.windows.is_empty());
    assert!(result.samples.is_empty());
    assert!(result.account.is_none());
}
