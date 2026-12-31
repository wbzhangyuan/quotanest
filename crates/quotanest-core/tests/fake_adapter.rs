//! [`FakeAgentAdapter`] 的用例。
//!
//! 端口把「没装」与「探测本身出错」分成 `Ok(None)` 与 `Err`，Registry 为两者记
//! 不同的 notice，所以假实现两条路都要能造得出来。

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::domain::{
    AgentInfo, Evidence, EvidenceKind, Installation, QuotaError, QuotaErrorKind, QuotaReading,
};
use quotanest_core::ports::{
    ActivityBatch, AgentAdapter, OffsetLookup, Platform, PortError, ReadOffset,
};
use quotanest_core::testing::{FakeAgentAdapter, FakePlatform};

fn info() -> AgentInfo {
    AgentInfo::new("claude", "Claude Code")
}

fn platform() -> Arc<dyn Platform> {
    Arc::new(FakePlatform::new())
}

fn installation() -> Installation {
    Installation {
        executable: Some("/usr/local/bin/claude".to_string()),
        ..Installation::default()
    }
}

fn day() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap()
}

fn turn_started() -> Evidence {
    Evidence::new(
        "s1",
        day(),
        EvidenceKind::TurnStarted {
            turn_id: "t1".to_string(),
        },
    )
}

/// `collect` 要的回调：不管问哪个文件都回同一个偏移。
fn always(offset: Option<ReadOffset>) -> impl Fn(&str) -> Option<ReadOffset> + Send + Sync {
    move |_: &str| offset.clone()
}

// ---------------------------------------------------- FakeAgentAdapter.detect

/// 没装时返回 null。
#[tokio::test]
async fn detect_returns_none_when_not_installed() {
    let adapter = FakeAgentAdapter::builder(info()).build();
    assert_eq!(adapter.detect(&platform()).await, Ok(None));
}

/// 返回配置好的安装信息。
#[tokio::test]
async fn detect_returns_the_configured_installation() {
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .build();
    assert_eq!(adapter.detect(&platform()).await, Ok(Some(installation())));
}

/// 补充：探测本身出错，对应 Registry 的另一种 notice。
#[tokio::test]
async fn detect_can_report_a_probe_failure() {
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .detect_error(PortError::new("ProbeFailed"))
        .build();
    assert_eq!(
        adapter.detect(&platform()).await,
        Err(PortError::new("ProbeFailed"))
    );
}

// ----------------------------------------------------- FakeAgentAdapter.quota

/// 读数与错误都没给时没有这个能力。
#[test]
fn quota_is_absent_when_neither_reading_nor_error_is_configured() {
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .build();
    assert!(adapter.quota(&installation(), &platform()).is_none());
}

/// read() 返回配置好的读数。
#[tokio::test]
async fn quota_read_returns_the_configured_reading() {
    let reading = QuotaReading::new(day());
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .reading(reading.clone())
        .build();

    let capability = adapter.quota(&installation(), &platform());

    let capability = capability.expect("配了读数就有额度能力");
    assert_eq!(capability.read().await, Ok(reading));
}

/// `read()` 交出配置好的 `QuotaError`——是 `Err`，不是 panic。
#[tokio::test]
async fn quota_read_returns_the_configured_error() {
    let error = QuotaError::new(QuotaErrorKind::NotLoggedIn);
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .error(error.clone())
        .build();

    let capability = adapter.quota(&installation(), &platform());

    let capability = capability.expect("配了错误也有额度能力");
    assert_eq!(capability.read().await, Err(error));
}

// -------------------------------------------------- FakeAgentAdapter.activity

/// 没给证据时没有这个能力。
#[test]
fn activity_is_absent_when_no_evidence_is_configured() {
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .build();
    assert!(adapter.activity(&installation(), &platform()).is_none());
}

/// collect() 返回配置好的证据、新偏移与要撤回的来源。
#[tokio::test]
async fn activity_collect_returns_the_configured_batch() {
    let evidence = vec![turn_started()];
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .evidence(evidence.clone())
        .offsets([("/data/logs/a.jsonl", ReadOffset::new(120))])
        .reset_sources(["/data/logs/b.jsonl"])
        .watched_directories(["/data/logs"])
        .build();

    let capability = adapter.activity(&installation(), &platform());

    let capability = capability.expect("给了证据就有活动能力");
    assert_eq!(capability.watched_directories(), ["/data/logs".to_string()]);

    let lookup = always(Some(ReadOffset::new(40)));
    let batch = capability
        .collect(day(), &lookup as OffsetLookup<'_>)
        .await
        .unwrap();

    assert_eq!(batch.evidence, evidence);
    assert_eq!(
        batch.offsets,
        BTreeMap::from([("/data/logs/a.jsonl".to_string(), ReadOffset::new(120))])
    );
    assert_eq!(batch.reset_sources, vec!["/data/logs/b.jsonl".to_string()]);
    assert_eq!(
        adapter.observed_offsets(),
        BTreeMap::from([("/data/logs/a.jsonl".to_string(), Some(ReadOffset::new(40)))]),
        "每个要读的文件都先问过调用方上次读到哪里，被撤回的那个不问"
    );
}

/// 空证据列表仍然算有这个能力。
#[test]
fn an_empty_evidence_list_still_counts_as_having_the_capability() {
    let adapter = FakeAgentAdapter::builder(info())
        .installation(installation())
        .evidence([])
        .build();
    assert!(adapter.activity(&installation(), &platform()).is_some());
}

// ------------------------------------------------------- ActivityBatch 相等性

/// 空批次三个字段都是空的。
#[test]
fn an_empty_activity_batch_has_three_empty_fields() {
    let batch = ActivityBatch::default();
    assert!(batch.evidence.is_empty());
    assert!(batch.offsets.is_empty());
    assert!(batch.reset_sources.is_empty());
}
