//! 报告组装的用例：一个切片失败不牵连别的切片、额度读取失败时保留上次成功值、
//! notice 文案、同一会话多条回合保留输入里最后出现的那条。
//!
//! `notices` 是 `BTreeMap`，键按字典序输出；JSON 对象成员序没有语义，
//! 客户端只当 Map 读。`AgentSlice` 只断言 `==` 不断言哈希：
//! `QuotaWindow.remaining_pct` 是 `f64`，不能 `derive(Eq, Hash)`。

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use quotanest_core::domain::{
    ActivitySnapshot, AgentSlice, QuotaError, QuotaErrorKind, assemble_report, quota_notice_text,
};
use quotanest_protocol::{AccountInfo, QuotaWindow, Session, TokenBucket, Turn, TurnState};

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, 0).unwrap()
}

fn session(vendor: &str, id: &str, last_activity_at: DateTime<Utc>) -> Session {
    Session {
        id: id.to_string(),
        vendor: vendor.to_string(),
        title: id.to_string(),
        workspace: None,
        model: None,
        started_at: None,
        last_activity_at,
        is_live: false,
    }
}

fn turn(vendor: &str, session_id: &str, turn_id: &str, observed_at: DateTime<Utc>) -> Turn {
    Turn {
        session_id: session_id.to_string(),
        turn_id: turn_id.to_string(),
        vendor: vendor.to_string(),
        state: TurnState::Completed,
        started_at: None,
        observed_at,
        message: None,
    }
}

fn account(vendor: &str, key: &str) -> AccountInfo {
    AccountInfo {
        vendor: vendor.to_string(),
        key: key.to_string(),
        plan: None,
        email: None,
        observed_at: at(0, 0),
        is_current: true,
    }
}

fn window(id: &str, vendor: &str, label: &str, remaining_pct: f64) -> QuotaWindow {
    QuotaWindow {
        id: id.to_string(),
        vendor: vendor.to_string(),
        label: label.to_string(),
        remaining_pct,
        observed_at: at(10, 0),
        reset_at: None,
        window_duration: None,
        account_key: None,
        model_family: None,
    }
}

fn day() -> TimeDelta {
    TimeDelta::hours(24)
}

// ------------------------------------------------------------ assembleReport

/// 两个 Agent 的 sessions/turns 合并，且按最近活动时间降序排列。
#[test]
fn merges_sessions_and_turns_ordered_by_last_activity_desc() {
    let claude = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "c1", at(10, 0))],
            vec![turn("Claude", "c1", "t1", at(10, 0))],
        )),
        ..AgentSlice::new("Claude")
    };
    let codex = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Codex", "x1", at(11, 0))],
            vec![turn("Codex", "x1", "t2", at(11, 0))],
        )),
        ..AgentSlice::new("Codex")
    };

    let report = assemble_report(at(12, 0), day(), &[claude, codex], vec![]);

    // Codex 的会话活动更晚，应该排在前面；回合顺序跟着会话顺序走。
    let ids: Vec<&str> = report.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["x1", "c1"]);
    let turn_ids: Vec<&str> = report.turns.iter().map(|t| t.turn_id.as_str()).collect();
    assert_eq!(turn_ids, ["t2", "t1"]);
}

/// last_activity_at 相同时按 vendor、id 字典序稳定排序。
#[test]
fn ties_broken_by_vendor_then_id() {
    let tie = at(10, 0);
    let a = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Codex", "b", tie)],
            vec![],
        )),
        ..AgentSlice::new("Codex")
    };
    let b = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "a", tie)],
            vec![],
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), day(), &[a, b], vec![]);

    // vendor 'Claude' < 'Codex'，与切片传入顺序无关。
    let vendors: Vec<&str> = report.sessions.iter().map(|s| s.vendor.as_str()).collect();
    assert_eq!(vendors, ["Claude", "Codex"]);
}

/// vendor 相同、last_activity_at 相同时再按 id 升序，排序是全序、结果可复现。
#[test]
fn ties_within_one_vendor_broken_by_id() {
    let tie = at(10, 0);
    let slice = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![
                session("Claude", "c", tie),
                session("Claude", "a", tie),
                session("Claude", "b", tie),
            ],
            vec![],
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), day(), &[slice], vec![]);

    let ids: Vec<&str> = report.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
}

/// 额度读取失败时保留上次窗口，并在 notices 里写中文原因。
#[test]
fn quota_error_keeps_the_stale_window_and_writes_a_notice() {
    let stale = QuotaWindow {
        observed_at: at(9, 0),
        ..window("claude:five_hour", "Claude", "5h", 40.0)
    };
    let slice = AgentSlice {
        quotas: vec![stale.clone()],
        quota_error: Some(QuotaError::with_detail(
            QuotaErrorKind::EngineFailed,
            "子进程退出码 1",
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), day(), &[slice], vec![]);

    assert_eq!(report.quotas, vec![stale]);
    let notice = &report.notices["Claude"];
    assert!(notice.contains("额度读取失败"), "{notice}");
    assert!(notice.contains("子进程退出码 1"), "{notice}");
}

/// 五种 QuotaErrorKind 各有互不相同的文案。
#[test]
fn five_error_kinds_have_five_distinct_texts() {
    let kinds = [
        QuotaErrorKind::NotInstalled,
        QuotaErrorKind::NotLoggedIn,
        QuotaErrorKind::NoPlanQuota,
        QuotaErrorKind::EngineFailed,
        QuotaErrorKind::Timeout,
    ];
    let mut texts: Vec<String> = kinds
        .iter()
        .map(|&kind| quota_notice_text(&QuotaError::new(kind)))
        .collect();
    texts.sort();
    texts.dedup();
    assert_eq!(texts.len(), kinds.len(), "五条文案必须互不相同");
}

/// 五条 notice 文案逐字钉死：它们是用户看得见的输出。
#[test]
fn error_texts_are_pinned() {
    let expected = [
        (QuotaErrorKind::NotInstalled, "未安装客户端"),
        (QuotaErrorKind::NotLoggedIn, "未登录"),
        (QuotaErrorKind::NoPlanQuota, "当前套餐没有额度信息"),
        (QuotaErrorKind::EngineFailed, "额度读取失败"),
        (QuotaErrorKind::Timeout, "额度读取超时"),
    ];
    for (kind, text) in expected {
        assert_eq!(quota_notice_text(&QuotaError::new(kind)), text);
    }
}

/// detail 非空时追加在中文全角括号里。
#[test]
fn detail_is_appended_in_fullwidth_parentheses() {
    assert_eq!(
        quota_notice_text(&QuotaError::with_detail(QuotaErrorKind::Timeout, "5s")),
        "额度读取超时（5s）"
    );
}

/// detail 为空字符串时不追加空括号。
#[test]
fn empty_detail_adds_no_empty_parentheses() {
    assert_eq!(
        quota_notice_text(&QuotaError::with_detail(QuotaErrorKind::Timeout, "")),
        quota_notice_text(&QuotaError::new(QuotaErrorKind::Timeout))
    );
}

/// 某个 Agent 没有活动快照，只影响它自己那一格。
#[test]
fn missing_activity_only_affects_its_own_slot() {
    let with_activity = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "c1", at(10, 0))],
            vec![turn("Claude", "c1", "t1", at(10, 0))],
        )),
        ..AgentSlice::new("Claude")
    };
    let without_activity = AgentSlice::new("Codex");

    let report = assemble_report(at(12, 0), day(), &[with_activity, without_activity], vec![]);

    // Codex 没有活动能力，不贡献会话/回合，但不影响 Claude 那一格。
    let ids: Vec<&str> = report.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["c1"]);
    let turn_ids: Vec<&str> = report.turns.iter().map(|t| t.turn_id.as_str()).collect();
    assert_eq!(turn_ids, ["t1"]);
}

/// accounts 只收集非空账号，按切片顺序排列。
#[test]
fn accounts_collected_in_slice_order_skipping_none() {
    let slices = [
        AgentSlice {
            account: Some(account("Claude", "k1")),
            ..AgentSlice::new("Claude")
        },
        AgentSlice::new("Codex"),
        AgentSlice {
            account: Some(account("Gemini", "k2")),
            ..AgentSlice::new("Gemini")
        },
    ];

    let report = assemble_report(at(12, 0), day(), &slices, vec![]);

    let keys: Vec<&str> = report.accounts.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["k1", "k2"]);
}

/// usage 原样透传，不过滤也不排序。
#[test]
fn usage_is_passed_through_untouched() {
    let buckets = vec![
        TokenBucket::empty(at(11, 0), "Codex", "gpt-5"),
        TokenBucket::empty(at(9, 0), "Claude", "opus"),
    ];

    let report = assemble_report(at(12, 0), day(), &[], buckets.clone());

    // 比内容：顺序没变、条数没变，组装没有重排 usage。
    assert_eq!(report.usage, buckets);
}

/// generated_at 等于传入的 now（类型已保证是 UTC）。
#[test]
fn generated_at_equals_now() {
    let now = at(20, 0);
    let report = assemble_report(now, day(), &[], vec![]);
    assert_eq!(report.generated_at, now);
}

/// history 之外的会话被丢弃，它的回合也一并丢弃。
#[test]
fn sessions_outside_history_are_dropped_along_with_their_turns() {
    let slice = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![
                session("Claude", "fresh", at(11, 0)),
                // 远早于 cutoff。
                session("Claude", "stale", at(0, 0)),
            ],
            vec![
                turn("Claude", "fresh", "t1", at(11, 0)),
                turn("Claude", "stale", "t2", at(0, 0)),
            ],
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), TimeDelta::hours(1), &[slice], vec![]);

    let ids: Vec<&str> = report.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["fresh"]);
    let turn_ids: Vec<&str> = report.turns.iter().map(|t| t.turn_id.as_str()).collect();
    assert_eq!(turn_ids, ["t1"]);
}

/// 恰好落在 history 边界上的会话被保留（左闭区间）。
#[test]
fn session_exactly_on_the_history_boundary_is_kept() {
    let now = at(12, 0);
    let boundary = session("Claude", "boundary", now - TimeDelta::hours(1));
    let slice = AgentSlice {
        activity: Some(ActivitySnapshot::new(vec![boundary], vec![])),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(now, TimeDelta::hours(1), &[slice], vec![]);

    let ids: Vec<&str> = report.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["boundary"]);
}

/// 回合所属的会话没有保留下来时，回合也没有落脚点，被丢弃。
#[test]
fn turn_without_a_surviving_session_is_dropped() {
    // 状态机正常情况下不会产出这种数据（回合必然有对应会话），这里模拟
    // 极端输入，验证组装函数本身不会 panic 或凭空造出会话。
    let slice = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![],
            vec![turn("Claude", "ghost", "t1", at(10, 0))],
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), day(), &[slice], vec![]);

    assert!(report.turns.is_empty());
}

/// 多个切片的 quotas 按切片顺序拼接。
#[test]
fn quotas_concatenated_in_slice_order() {
    let claude_window = window("claude:five_hour", "Claude", "5h", 50.0);
    let codex_window = window("codex:weekly", "Codex", "周窗口", 80.0);

    let slices = [
        AgentSlice {
            quotas: vec![claude_window.clone()],
            ..AgentSlice::new("Claude")
        },
        AgentSlice {
            quotas: vec![codex_window.clone()],
            ..AgentSlice::new("Codex")
        },
    ];

    let report = assemble_report(at(12, 0), day(), &slices, vec![]);

    assert_eq!(report.quotas, vec![claude_window, codex_window]);
}

/// AgentSlice 按值比较，列表字段也参与相等判定。
///
/// 只比 `==` 不比哈希：`QuotaWindow.remaining_pct` 是 `f64`，不能 `derive(Hash)`。
#[test]
fn agent_slice_compares_by_value_including_lists() {
    let w = window("claude:five_hour", "Claude", "5h", 50.0);
    let a = AgentSlice {
        quotas: vec![w.clone()],
        ..AgentSlice::new("Claude")
    };
    let b = AgentSlice {
        quotas: vec![w],
        ..AgentSlice::new("Claude")
    };
    let c = AgentSlice::new("Claude");

    assert_eq!(a, b);
    assert_ne!(a, c);
}

/// AgentSlice 的 activity 与 quota_error 也按值比较。
#[test]
fn agent_slice_compares_activity_and_quota_error_by_value() {
    let make = || AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "c1", at(10, 0))],
            vec![turn("Claude", "c1", "t1", at(10, 0))],
        )),
        quota_error: Some(QuotaError::with_detail(QuotaErrorKind::Timeout, "slow")),
        ..AgentSlice::new("Claude")
    };
    let a = make();
    let b = make();
    let other = AgentSlice {
        activity: a.activity.clone(),
        quota_error: Some(QuotaError::with_detail(QuotaErrorKind::Timeout, "fast")),
        ..AgentSlice::new("Claude")
    };

    // 两个切片字段结构完全相同但对象不同，仍然相等；detail 不同则不等。
    assert_eq!(a, b);
    assert_ne!(a, other);
}

/// 跨厂商同名 sessionId 互不串位，各自的回合都保留。
#[test]
fn same_session_id_across_vendors_does_not_cross_wire() {
    let claude = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "session-1", at(10, 0))],
            vec![turn("Claude", "session-1", "claude-turn", at(10, 0))],
        )),
        ..AgentSlice::new("Claude")
    };
    let codex = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Codex", "session-1", at(11, 0))],
            vec![turn("Codex", "session-1", "codex-turn", at(11, 0))],
        )),
        ..AgentSlice::new("Codex")
    };

    let report = assemble_report(at(12, 0), day(), &[claude, codex], vec![]);

    // 会话 id 只在 vendor 内唯一：Codex 更晚排前，回合各归各的会话，一条不丢。
    let vendors: Vec<&str> = report.sessions.iter().map(|s| s.vendor.as_str()).collect();
    assert_eq!(vendors, ["Codex", "Claude"]);
    let turn_ids: Vec<&str> = report.turns.iter().map(|t| t.turn_id.as_str()).collect();
    assert_eq!(turn_ids, ["codex-turn", "claude-turn"]);
    let turn_vendors: Vec<&str> = report.turns.iter().map(|t| t.vendor.as_str()).collect();
    assert_eq!(turn_vendors, ["Codex", "Claude"]);
}

/// 前置假设被违反时：同一会话有多条回合，保留输入里最后出现的那条，
/// 不按 observed_at 挑（后写覆盖先写）。
#[test]
fn duplicate_turns_for_one_session_keep_the_last_in_input_order() {
    let slice = AgentSlice {
        activity: Some(ActivitySnapshot::new(
            vec![session("Claude", "c1", at(10, 0))],
            vec![
                // observed_at 更晚的排在前面，仍然被后面那条覆盖。
                turn("Claude", "c1", "later", at(11, 0)),
                turn("Claude", "c1", "last-in-input", at(9, 0)),
            ],
        )),
        ..AgentSlice::new("Claude")
    };

    let report = assemble_report(at(12, 0), day(), &[slice], vec![]);

    let turn_ids: Vec<&str> = report.turns.iter().map(|t| t.turn_id.as_str()).collect();
    assert_eq!(turn_ids, ["last-in-input"]);
}
