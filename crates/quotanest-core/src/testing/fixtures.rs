//! 各测试文件共用的最小造数据帮手：虚拟时间起点、一段「开了会话、跑了一个回合」的证据。

use chrono::{DateTime, TimeDelta, TimeZone, Utc};

use crate::domain::{Evidence, EvidenceKind};

/// 虚拟时间的起点。
pub fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
        .single()
        .expect("2026-01-01T00:00:00Z 是合法时刻")
}

/// 造一段「开了会话、跑了一个回合」的证据。
///
/// `completed` 为真时最后补一条 `TurnCompleted`，回合因此进入 `Completed`。
pub fn turn_evidence(
    session_id: &str,
    turn_id: &str,
    at: DateTime<Utc>,
    completed: bool,
) -> Vec<Evidence> {
    let mut evidence = vec![
        Evidence::new(
            session_id,
            at,
            EvidenceKind::SessionMeta {
                title: Some("会话".to_string()),
                workspace: Some("demo".to_string()),
                model: Some("sonnet".to_string()),
                entrypoint: None,
            },
        ),
        Evidence::new(
            session_id,
            at,
            EvidenceKind::TurnStarted {
                turn_id: turn_id.to_string(),
            },
        ),
    ];
    if completed {
        evidence.push(Evidence::new(
            session_id,
            at + TimeDelta::seconds(1),
            EvidenceKind::TurnCompleted {
                message: Some("好了".to_string()),
            },
        ));
    }
    evidence
}
