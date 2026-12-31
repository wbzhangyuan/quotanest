use chrono::{DateTime, TimeDelta, Utc};
use quotanest_core::domain::compact_summary::{
    QuotaLevel, STALE_AFTER_SECONDS, SummaryContext, compact_summary, menu_quota_availability,
    quota_level, remaining_pct_int,
};
use quotanest_protocol::models::{AccountInfo, QuotaWindow, TokenBucket, UsageReport};

const DEFAULTS: &[&str] = &[
    "codex:primary",
    "codex:secondary",
    "claude:five_hour",
    "claude:seven_day",
];
const THRESHOLDS: &[f64] = &[20.0, 0.0];

#[test]
fn menu_period_selects_requested_or_only_available_window() {
    let context = ctx("2026-09-21T00:02:00Z");
    for vendor in ["codex", "claude"] {
        for (short, weekly) in [(true, true), (false, true), (true, false), (false, false)] {
            let mut report = UsageReport::empty(context.now);
            if short {
                report.quotas.push(reading(vendor, "short", 18000, 70.0));
            }
            if weekly {
                report.quotas.push(reading(vendor, "week", 604800, 30.0));
            }
            let summary = compact_summary(Some(&report), &context);
            assert_eq!(menu_quota_availability(&report, vendor), (short, weekly));
            let agent = if vendor == "codex" {
                summary.codex
            } else {
                summary.claude
            };
            assert_eq!(
                agent
                    .menu_window(false)
                    .map(|(q, week)| (q.remaining_pct_int, week)),
                if short {
                    Some((70, false))
                } else if weekly {
                    Some((30, true))
                } else {
                    None
                }
            );
            assert_eq!(
                agent
                    .menu_window(true)
                    .map(|(q, week)| (q.remaining_pct_int, week)),
                if weekly {
                    Some((30, true))
                } else {
                    short.then_some((70, false))
                }
            );
        }
    }
}

#[test]
fn menu_period_options_exclude_other_accounts_models_and_unreliable_readings() {
    let mut report = UsageReport::empty(ctx("2026-09-21T00:02:00Z").now);
    let mut foreign = reading("codex", "other", 18000, 40.0);
    foreign.account_key = Some("other-account".into());
    let mut model = reading("codex", "model", 18000, 50.0);
    model.model_family = Some("fable".into());
    report.quotas = vec![foreign, model, reading("codex", "week", 604800, 30.0)];
    assert_eq!(menu_quota_availability(&report, "codex"), (false, true));
    assert_eq!(menu_quota_availability(&report, "claude"), (false, false));
    report.notices.insert("codex".into(), "获取失败".into());
    assert_eq!(menu_quota_availability(&report, "codex"), (false, false));
    report.notices.clear();
    report.generated_at += TimeDelta::seconds(STALE_AFTER_SECONDS as i64);
    assert_eq!(menu_quota_availability(&report, "codex"), (false, false));
}

#[test]
fn fable_is_independent_current_account_weekly_quota_with_shared_quality_rules() {
    let context = ctx("2026-09-21T00:20:00Z");
    let mut report = UsageReport::empty(context.now);
    report.accounts.push(
        serde_json::from_value(serde_json::json!({
            "key": "mine", "vendor": "claude", "isCurrent": true,
            "observedAt": "2026-09-21T00:01:00.000000Z"
        }))
        .unwrap(),
    );
    let model = |family: &str, key: &str, duration: i64, pct: f64| {
        let mut q = reading("claude", &format!("claude:{family}"), duration, pct);
        q.model_family = Some(family.into());
        q.account_key = Some(key.into());
        q
    };
    report.quotas = vec![
        reading("claude", "claude:five_hour", 18000, 90.0),
        reading("claude", "claude:seven_day", 604800, 60.0),
        model("sonnet", "mine", 604800, 99.0),
        model("Fable", "other", 604800, 1.0),
        model("Fable", "mine", 18000, 2.0),
    ];
    assert!(
        compact_summary(Some(&report), &context)
            .claude
            .fable_weekly
            .is_none()
    );
    for family in ["Fable", "fable5"] {
        let mut q = model(family, "mine", 604800, 12.5);
        q.reset_at = Some(context.now - TimeDelta::minutes(1));
        report.quotas.push(q);
        let summary = compact_summary(Some(&report), &context);
        let fable = summary.claude.fable_weekly.unwrap();
        assert_eq!(fable.remaining_pct_int, 13);
        assert_eq!(fable.level, QuotaLevel::Low);
        assert!(fable.stale);
        assert_eq!(summary.claude.short.unwrap().remaining_pct_int, 90);
        assert_eq!(summary.claude.weekly.unwrap().remaining_pct_int, 60);
        report.quotas.pop();
    }
    let mut older = model("fable", "mine", 604800, 80.0);
    older.observed_at -= TimeDelta::minutes(1);
    report.quotas.push(older);
    report.quotas.push(model("fable5", "mine", 604800, 15.0));
    assert_eq!(
        compact_summary(Some(&report), &context)
            .claude
            .fable_weekly
            .unwrap()
            .remaining_pct_int,
        15
    );
}

fn reading(vendor: &str, id: &str, duration: i64, pct: f64) -> QuotaWindow {
    serde_json::from_value(serde_json::json!({
        "vendor": vendor, "id": id, "label": "额度", "remainingPct": pct,
        "windowDurationSeconds": duration, "observedAt": "2026-09-21T00:01:00.000000Z"
    }))
    .unwrap()
}

/// 东八区 2026-09-21：本地零点是 UTC 2026-09-20T16:00。
fn ctx(now: &str) -> SummaryContext<'static> {
    SummaryContext {
        now: now.parse::<DateTime<Utc>>().unwrap(),
        today_start: "2026-09-20T16:00:00Z".parse().unwrap(),
        thresholds: THRESHOLDS,
        default_window_ids: DEFAULTS,
    }
}

#[test]
fn missing_report_and_missing_windows_are_not_zero() {
    let context = ctx("2026-09-21T00:02:00Z");
    let missing = compact_summary(None, &context);
    assert!(missing.codex.short.is_none());
    assert_eq!(missing.codex.today_tokens, None);
    assert_eq!(missing.claude.today_tokens, None);
    assert_eq!(missing.stale_after_seconds, STALE_AFTER_SECONDS);
    let empty = compact_summary(Some(&UsageReport::empty(context.now)), &context);
    assert_eq!(empty.codex.today_tokens, Some(0));
    assert_eq!(empty.claude.today_tokens, Some(0));
    assert!(empty.codex.short.is_none());
}

#[test]
fn default_bucket_and_current_account_win_over_extra_buckets() {
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    report.accounts.push(
        serde_json::from_value::<AccountInfo>(serde_json::json!({
            "key": "current", "vendor": "codex", "isCurrent": true,
            "observedAt": "2026-09-21T00:01:00.000000Z"
        }))
        .unwrap(),
    );
    let mut old = reading("codex", "codex:primary", 18000, 0.0);
    old.account_key = Some("previous".into());
    let mut current = reading("codex", "codex:primary", 18000, 72.0);
    current.account_key = Some("current".into());
    report.quotas = vec![
        old,
        reading("codex", "codex:extra:primary", 18000, 99.0),
        current,
        reading("codex", "codex:secondary", 604800, 38.0),
    ];
    let summary = compact_summary(Some(&report), &context);
    assert_eq!(summary.codex.short.unwrap().remaining_pct, 72.0);
    assert_eq!(summary.codex.weekly.unwrap().remaining_pct, 38.0);
    assert!(summary.claude.short.is_none());
    let json = serde_json::to_string(&summary.claude).unwrap();
    assert!(!json.contains("account"));
}

#[test]
fn default_window_ids_come_from_the_caller_not_core() {
    let mut context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    report.quotas = vec![
        reading("codex", "codex:extra:primary", 18000, 99.0),
        reading("codex", "codex:primary", 18000, 72.0),
    ];
    // 同时长、同观测时间的两个通用窗口：调用方说谁是默认就选谁。
    context.default_window_ids = &["codex:extra:primary"];
    let summary = compact_summary(Some(&report), &context);
    assert_eq!(summary.codex.short.unwrap().remaining_pct, 99.0);
    // 没有默认列表时退回 id 字典序，不 panic。
    context.default_window_ids = &[];
    let summary = compact_summary(Some(&report), &context);
    assert_eq!(summary.codex.short.unwrap().remaining_pct, 99.0);
}

#[test]
fn expired_reset_does_not_refill_and_old_observation_stays_old() {
    let context = ctx("2026-09-21T00:20:00Z");
    let mut quota = reading("codex", "codex:primary", 18000, 0.0);
    quota.reset_at = Some(context.now - TimeDelta::minutes(1));
    let mut report = UsageReport::empty(context.now);
    report.quotas.push(quota);
    let summary = compact_summary(Some(&report), &context);
    let quota = summary.codex.short.unwrap();
    assert!(quota.stale);
    assert_eq!(quota.remaining_pct, 0.0);
    assert_eq!(quota.level, QuotaLevel::Empty);
}

#[test]
fn stale_flips_exactly_after_the_shared_threshold() {
    let observed = "2026-09-21T00:01:00Z".parse::<DateTime<Utc>>().unwrap();
    let mut report = UsageReport::empty(observed);
    report
        .quotas
        .push(reading("codex", "codex:primary", 18000, 50.0));
    let fresh = ctx("2026-09-21T00:16:00Z");
    assert!(
        !compact_summary(Some(&report), &fresh)
            .codex
            .short
            .unwrap()
            .stale
    );
    let late = ctx("2026-09-21T00:16:01Z");
    assert!(
        compact_summary(Some(&report), &late)
            .codex
            .short
            .unwrap()
            .stale
    );
    // 厂商带 notice 时即使刚采集也算过期。
    report.notices.insert("codex".into(), "引擎不可用".into());
    assert!(
        compact_summary(Some(&report), &fresh)
            .codex
            .short
            .unwrap()
            .stale
    );
}

#[test]
fn level_uses_caller_thresholds_like_the_frontend() {
    assert_eq!(quota_level(0.0, THRESHOLDS), QuotaLevel::Empty);
    assert_eq!(quota_level(-1.0, THRESHOLDS), QuotaLevel::Empty);
    assert_eq!(quota_level(20.0, THRESHOLDS), QuotaLevel::Low);
    assert_eq!(quota_level(20.1, THRESHOLDS), QuotaLevel::Ok);
    assert_eq!(quota_level(10.0, &[]), QuotaLevel::Ok);
    assert_eq!(quota_level(10.0, &[0.0]), QuotaLevel::Ok);
    assert_eq!(quota_level(f64::NAN, THRESHOLDS), QuotaLevel::Ok);
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    report
        .quotas
        .push(reading("codex", "codex:primary", 18000, 15.0));
    let json = serde_json::to_value(compact_summary(Some(&report), &context)).unwrap();
    assert_eq!(json["codex"]["short"]["level"], "low");
}

#[test]
fn today_tokens_are_per_vendor_from_local_midnight_without_upper_bound() {
    let context = ctx("2026-09-21T00:20:00Z");
    let mut report = UsageReport::empty(context.now);
    for (at, vendor, value) in [
        ("2026-09-20T15:45:00Z", "codex", 999),
        ("2026-09-20T16:00:00Z", "codex", 1),
        ("2026-09-21T00:00:00Z", "codex", 2),
        ("2026-09-21T00:15:00Z", "claude", 5),
        ("2026-09-22T09:00:00Z", "codex", 100),
    ] {
        let mut bucket = TokenBucket::empty(at.parse::<DateTime<Utc>>().unwrap(), vendor, "m");
        bucket.input = value;
        bucket.output = value;
        bucket.cache_read = value;
        bucket.cache_write = value;
        report.usage.push(bucket);
    }
    let summary = compact_summary(Some(&report), &context);
    // 零点前的 999 不计；不设上界，所以 22 日那桶也计入。
    assert_eq!(summary.codex.today_tokens, Some((1 + 2 + 100) * 4));
    assert_eq!(summary.claude.today_tokens, Some(20));
    assert_eq!(summary.other_today_tokens, None);
    let json = serde_json::to_value(&summary).unwrap();
    assert!(json.get("todayTokens").is_none(), "顶层不再有合计");
    assert!(json.get("otherTodayTokens").is_none(), "无其它厂商时省略");

    // antigravity 有今日用量或额度时进入 summary.antigravity，不重复计入 other_today_tokens。
    let mut agy_yesterday = TokenBucket::empty(
        "2026-09-20T15:45:00Z".parse::<DateTime<Utc>>().unwrap(),
        "antigravity",
        "gemini-4-neon-high",
    );
    agy_yesterday.input = 500;
    let mut agy_today = TokenBucket::empty(
        "2026-09-21T00:00:00Z".parse::<DateTime<Utc>>().unwrap(),
        "antigravity",
        "gemini-4-neon-high",
    );
    agy_today.input = 30;
    agy_today.output = 10;
    agy_today.cache_read = 60;
    report.usage.push(agy_yesterday);
    report.usage.push(agy_today);
    report
        .quotas
        .push(reading("antigravity", "antigravity:gemini-5h", 18000, 53.3));
    report.quotas.push(reading(
        "antigravity",
        "antigravity:gemini-weekly",
        604_800,
        86.8,
    ));
    let with_agy = compact_summary(Some(&report), &context);
    let agy_summary = with_agy
        .antigravity
        .as_ref()
        .expect("应有 antigravity 摘要");
    assert_eq!(agy_summary.today_tokens, Some(100));
    assert_eq!(agy_summary.short.as_ref().unwrap().remaining_pct_int, 53);
    assert_eq!(agy_summary.weekly.as_ref().unwrap().remaining_pct_int, 87);
    assert_eq!(with_agy.other_today_tokens, None);

    // 除 codex / claude / antigravity 外的未知厂商汇总进 other_today_tokens。
    let mut extra_today = TokenBucket::empty(
        "2026-09-21T00:00:00Z".parse::<DateTime<Utc>>().unwrap(),
        "other-agent",
        "m",
    );
    extra_today.input = 42;
    report.usage.push(extra_today);
    let with_other = compact_summary(Some(&report), &context);
    assert_eq!(with_other.other_today_tokens, Some(42));
    let json_with_other = serde_json::to_value(&with_other).unwrap();
    assert_eq!(json_with_other["antigravity"]["todayTokens"], 100);
    assert_eq!(json_with_other["otherTodayTokens"], 42);
}

#[test]
fn integer_percentage_rounds_half_away_and_clamps() {
    assert_eq!(remaining_pct_int(72.5), 73);
    assert_eq!(remaining_pct_int(72.4), 72);
    assert_eq!(remaining_pct_int(99.6), 100);
    assert_eq!(remaining_pct_int(0.4), 0);
    assert_eq!(remaining_pct_int(-3.0), 0);
    assert_eq!(remaining_pct_int(120.0), 100);
    assert_eq!(remaining_pct_int(f64::NAN), 0);
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    report
        .quotas
        .push(reading("codex", "codex:primary", 18000, 72.5));
    let summary = compact_summary(Some(&report), &context);
    assert_eq!(summary.codex.short.unwrap().remaining_pct_int, 73);
}

#[test]
fn current_account_quotas_is_the_single_rule_for_which_windows_to_show() {
    use quotanest_core::domain::compact_summary::current_account_quotas;
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    let account = |key: &str, current: bool| {
        serde_json::from_value::<AccountInfo>(serde_json::json!({
            "key": key, "vendor": "codex", "isCurrent": current,
            "observedAt": "2026-09-21T00:01:00.000000Z"
        }))
        .unwrap()
    };
    let keyed = |id: &str, key: Option<&str>| {
        let mut q = reading("codex", id, 18000, 50.0);
        q.account_key = key.map(str::to_string);
        q
    };
    report.quotas = vec![
        keyed("codex:primary", Some("a")),
        keyed("codex:primary", Some("b")),
        keyed("codex:secondary", None),
        reading("claude", "claude:five_hour", 18000, 50.0),
    ];
    // 没有当前账号：只取不带账号的窗口，保持报告顺序。这条规则的前提是
    // 窗口与账号成对出现，由调度器与启动回填保证，见 tests/runtime.rs。
    let ids = |list: Vec<&QuotaWindow>| {
        list.into_iter()
            .map(|q| q.id.clone())
            .collect::<Vec<String>>()
    };
    assert_eq!(
        ids(current_account_quotas(&report, "codex")),
        ["codex:secondary"]
    );
    // 当前账号 a：a 的窗口加不带账号的窗口；b 的一律不画。
    report.accounts = vec![account("a", true), account("b", false)];
    let picked = current_account_quotas(&report, "codex");
    assert_eq!(ids(picked.clone()), ["codex:primary", "codex:secondary"]);
    assert_eq!(picked[0].account_key.as_deref(), Some("a"));
    // 其他厂商互不干扰。
    assert_eq!(
        ids(current_account_quotas(&report, "claude")),
        ["claude:five_hour"]
    );
}

/// 窗口与账号成对出现时，重启回填的旧读数照常显示——这正是 `RetainedQuota`
/// 要保住的前提。事故是只回填窗口、不回填账号，让这些读数被当成别人的删掉，见 docs/12。
#[test]
fn seeded_windows_show_up_when_their_account_came_back_with_them() {
    use quotanest_core::domain::compact_summary::current_account_quotas;
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    let seeded = |vendor: &str, id: &str, seconds: i64, pct: f64| {
        let mut q = reading(vendor, id, seconds, pct);
        q.account_key = Some(format!("hmac-of-{vendor}"));
        q
    };
    report.quotas = vec![
        seeded("claude", "claude:five_hour", 18000, 92.0),
        seeded("claude", "claude:seven_day", 604_800, 78.0),
        seeded("codex", "codex:primary", 18000, 61.0),
    ];
    for vendor in ["claude", "codex"] {
        report.accounts.push(
            serde_json::from_value::<AccountInfo>(serde_json::json!({
                "key": format!("hmac-of-{vendor}"), "vendor": vendor, "isCurrent": true,
                "observedAt": "2026-09-21T00:01:00.000000Z"
            }))
            .unwrap(),
        );
    }

    assert_eq!(current_account_quotas(&report, "claude").len(), 2);
    assert_eq!(current_account_quotas(&report, "codex").len(), 1);

    // 菜单栏与小组件的摘要同样要拿得到读数，不能显示成「—」。
    let summary = compact_summary(Some(&report), &context);
    assert_eq!(summary.claude.short.unwrap().remaining_pct, 92.0);
    assert_eq!(summary.claude.weekly.unwrap().remaining_pct, 78.0);
    assert_eq!(summary.codex.short.unwrap().remaining_pct, 61.0);
}

/// 有当前账号时仍然只画它的窗口：别的账号的窗口不许混进来。
#[test]
fn other_accounts_stay_hidden_once_the_current_one_is_known() {
    use quotanest_core::domain::compact_summary::current_account_quotas;
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    let keyed = |id: &str, key: &str, pct: f64| {
        let mut q = reading("claude", id, 18000, pct);
        q.account_key = Some(key.to_string());
        q
    };
    report.quotas = vec![
        keyed("claude:five_hour", "mine", 92.0),
        keyed("claude:five_hour", "theirs", 3.0),
    ];
    report.accounts.push(
        serde_json::from_value::<AccountInfo>(serde_json::json!({
            "key": "mine", "vendor": "claude", "isCurrent": true,
            "observedAt": "2026-09-21T00:01:00.000000Z"
        }))
        .unwrap(),
    );
    let picked = current_account_quotas(&report, "claude");
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].remaining_pct, 92.0);
    assert_eq!(
        compact_summary(Some(&report), &context)
            .claude
            .short
            .unwrap()
            .remaining_pct,
        92.0
    );
}

#[test]
fn configured_widgets_isolate_account_model_and_calendar_tokens() {
    use quotanest_core::domain::widget_content::widget_content;
    let context = ctx("2026-09-21T00:02:00Z");
    let mut report = UsageReport::empty(context.now);
    for (key, family, pct) in [
        (Some("mine"), None, 70.0),
        (Some("other"), None, 20.0),
        (None, None, 99.0),
        (Some("mine"), Some("fable"), 35.0),
    ] {
        let mut quota = reading("codex", "codex:primary", 18000, pct);
        quota.account_key = key.map(str::to_owned);
        quota.model_family = family.map(str::to_owned);
        report.quotas.push(quota);
    }
    for (vendor, model, start, input) in [
        ("codex", "a", "2026-09-20T15:45:00Z", 1000),
        ("codex", "a", "2026-09-20T16:00:00Z", 10),
        ("codex", "b", "2026-09-20T16:00:00Z", 20),
        ("claude", "a", "2026-09-20T16:00:00Z", 2000),
    ] {
        report.usage.push(
            serde_json::from_value(serde_json::json!({
                "vendor": vendor, "model": model, "start": start, "input": input,
                "output": 2, "cacheRead": 3, "cacheWrite": 4
            }))
            .unwrap(),
        );
    }
    let selected = widget_content(
        Some(&report),
        &context,
        "codex",
        Some("mine"),
        None,
        Some("a"),
    );
    assert_eq!(selected.short.unwrap().remaining_pct_int, 70);
    assert_eq!(selected.tokens.unwrap().total, 19);
    let model = widget_content(
        Some(&report),
        &context,
        "codex",
        Some("mine"),
        Some("fable"),
        None,
    );
    assert_eq!(model.short.unwrap().remaining_pct_int, 35);
    assert_eq!(model.tokens.unwrap().total, 48);
    let absent = widget_content(
        Some(&report),
        &context,
        "codex",
        Some("missing"),
        None,
        None,
    );
    assert!(absent.short.is_none());
    assert!(absent.weekly.is_none());
    assert!(
        widget_content(None, &context, "codex", None, None, None)
            .tokens
            .is_none()
    );
    let empty = widget_content(
        Some(&report),
        &context,
        "codex",
        None,
        None,
        Some("missing"),
    );
    assert_eq!(empty.tokens.unwrap().total, 0);
}
