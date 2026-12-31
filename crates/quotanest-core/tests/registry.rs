//! [`AgentRegistry`] 的用例：探测、能力获取、禁用、失败降级成 notice。
//!
//! 隐私那条规则在这里也验一遍——「能力工厂 panic 同样降级」与「detect 出错的摘要
//! 不带路径」两条钉的是同一件事：摘要经 `QuotaError::detail` 出境时不带正文。
//! 摘要本身在端口边界就压成了 `&'static str`（见 `PortError`），应用层不重做。

use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use quotanest_core::application::{AgentRegistry, DetectedAgent};
use quotanest_core::domain::{AgentInfo, Installation, QuotaError, QuotaErrorKind, QuotaReading};
use quotanest_core::ports::{
    ActivityCapability, AgentAdapter, Platform, PortError, PortResult, QuotaCapability,
};
use quotanest_core::testing::fixtures::t0;
use quotanest_core::testing::{FakeAgentAdapter, FakePlatform};

fn platform() -> Arc<dyn Platform> {
    Arc::new(FakePlatform::new())
}

/// 探测得到、但取能力时 panic 的 adapter。
///
/// 能力工厂是同步函数、没有 `Result`，所以「工厂炸了」只能用 panic 表达，
/// 由 `AgentRegistry::refresh` 兜住。
struct BrokenCapabilityAdapter {
    info: AgentInfo,
}

#[async_trait]
impl AgentAdapter for BrokenCapabilityAdapter {
    fn info(&self) -> &AgentInfo {
        &self.info
    }

    async fn detect(&self, _platform: &Arc<dyn Platform>) -> PortResult<Option<Installation>> {
        Ok(Some(Installation::default()))
    }

    fn quota(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn QuotaCapability>> {
        panic!("工厂炸了")
    }

    fn activity(
        &self,
        _installation: &Installation,
        _platform: &Arc<dyn Platform>,
    ) -> Option<Arc<dyn ActivityCapability>> {
        None
    }
}

// ========================================================== AgentRegistry::refresh

#[tokio::test]
async fn detects_agent_and_captures_three_capabilities_at_once() {
    let adapter = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
        .installation(Installation {
            executable: Some("/bin/claude".to_string()),
            ..Installation::default()
        })
        .evidence(Vec::new())
        .reading(QuotaReading::new(t0()))
        .build();
    let registry = AgentRegistry::new(vec![Arc::new(adapter)], platform(), BTreeSet::new());

    let detected = registry.refresh().await;

    assert_eq!(detected.len(), 1);
    let agent: &DetectedAgent = &detected[0];
    assert_eq!(agent.vendor(), "claude");
    assert_eq!(
        agent.installation.executable.as_deref(),
        Some("/bin/claude")
    );
    assert!(agent.quota.is_some());
    assert!(agent.activity.is_some());
    assert!(registry.notices().is_empty());
}

#[tokio::test]
async fn detect_returning_none_records_not_installed_others_unaffected() {
    let missing = FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex")).build();
    let present = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
        .evidence(Vec::new())
        .installation(Installation::default())
        .build();
    let registry = AgentRegistry::new(
        vec![Arc::new(missing), Arc::new(present)],
        platform(),
        BTreeSet::new(),
    );

    let detected = registry.refresh().await;

    assert_eq!(
        detected
            .iter()
            .map(DetectedAgent::vendor)
            .collect::<Vec<_>>(),
        vec!["claude"]
    );
    assert_eq!(
        registry.notices(),
        [(
            "codex".to_string(),
            QuotaError::new(QuotaErrorKind::NotInstalled)
        )]
        .into_iter()
        .collect()
    );
}

#[tokio::test]
async fn detect_erroring_records_engine_failed_with_summary_others_unaffected() {
    let broken = FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex"))
        .detect_error(PortError::new("DetectFailed"))
        .build();
    let present = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
        .evidence(Vec::new())
        .installation(Installation::default())
        .build();
    let registry = AgentRegistry::new(
        vec![Arc::new(broken), Arc::new(present)],
        platform(),
        BTreeSet::new(),
    );

    let detected = registry.refresh().await;

    assert_eq!(
        detected
            .iter()
            .map(DetectedAgent::vendor)
            .collect::<Vec<_>>(),
        vec!["claude"]
    );
    let notices = registry.notices();
    let notice = notices.get("codex").expect("codex 该有一条 notice");
    assert_eq!(notice.kind, QuotaErrorKind::EngineFailed);
    // 摘要只到类型名：notice 要发给客户端，异常正文里可能夹着本机路径。
    assert_eq!(notice.detail.as_deref(), Some("DetectFailed"));
}

#[tokio::test]
async fn capability_factory_panicking_also_degrades_to_engine_failed() {
    let broken = BrokenCapabilityAdapter {
        info: AgentInfo::new("broken", "broken"),
    };
    let registry = AgentRegistry::new(vec![Arc::new(broken)], platform(), BTreeSet::new());

    let detected = registry.refresh().await;

    assert!(detected.is_empty());
    let notices = registry.notices();
    let notice = notices.get("broken").expect("broken 该有一条 notice");
    assert_eq!(notice.kind, QuotaErrorKind::EngineFailed);
    // 摘要不带 panic 消息正文（"工厂炸了"），只是一个固定的分类词。
    assert!(
        !notice
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("工厂炸了")
    );
}

#[tokio::test]
async fn disabled_agent_is_neither_detected_nor_recorded() {
    let adapter = FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex")).build();
    let registry = AgentRegistry::new(
        vec![Arc::new(adapter)],
        platform(),
        BTreeSet::from(["codex".to_string()]),
    );

    let detected = registry.refresh().await;

    assert!(detected.is_empty());
    assert!(registry.notices().is_empty());
    assert!(registry.enabled_vendors().is_empty());
}

#[tokio::test]
async fn notices_recomputed_wholesale_each_refresh_not_accumulated() {
    let adapter = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code")).build();
    let adapter = Arc::new(adapter);
    let registry = AgentRegistry::new(vec![adapter.clone()], platform(), BTreeSet::new());

    registry.refresh().await;
    assert_eq!(
        registry.notices().keys().cloned().collect::<Vec<_>>(),
        vec!["claude".to_string()]
    );

    let adapter2 = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
        .installation(Installation::default())
        .build();
    let registry2 = AgentRegistry::new(vec![Arc::new(adapter2)], platform(), BTreeSet::new());
    registry2.refresh().await;
    assert!(registry2.notices().is_empty());
}

#[tokio::test]
async fn enabled_vendors_keeps_adapter_order_so_report_is_reproducible() {
    let registry = AgentRegistry::new(
        vec![
            Arc::new(FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code")).build()),
            Arc::new(FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex")).build()),
            Arc::new(FakeAgentAdapter::builder(AgentInfo::new("gemini", "Gemini")).build()),
        ],
        platform(),
        BTreeSet::from(["codex".to_string()]),
    );

    assert_eq!(
        registry.enabled_vendors(),
        vec!["claude".to_string(), "gemini".to_string()]
    );
}

#[tokio::test]
async fn adapters_accessor_exposes_construction_order() {
    let registry = AgentRegistry::new(
        vec![
            Arc::new(FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code")).build()),
            Arc::new(FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex")).build()),
        ],
        platform(),
        BTreeSet::new(),
    );

    assert_eq!(
        registry
            .adapters()
            .iter()
            .map(|adapter| adapter.info().id.clone())
            .collect::<Vec<_>>(),
        vec!["claude".to_string(), "codex".to_string()]
    );
}

#[tokio::test]
async fn disabled_agent_does_not_prevent_others_from_being_detected() {
    let disabled = FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex"))
        .installation(Installation::default())
        .build();
    let enabled = FakeAgentAdapter::builder(AgentInfo::new("claude", "Claude Code"))
        .installation(Installation::default())
        .build();
    let registry = AgentRegistry::new(
        vec![Arc::new(disabled), Arc::new(enabled)],
        platform(),
        BTreeSet::from(["codex".to_string()]),
    );

    let detected = registry.refresh().await;

    assert_eq!(
        detected
            .iter()
            .map(DetectedAgent::vendor)
            .collect::<Vec<_>>(),
        vec!["claude"]
    );
}

#[tokio::test]
async fn detect_error_summary_never_carries_the_original_message() {
    let broken = FakeAgentAdapter::builder(AgentInfo::new("codex", "Codex"))
        .detect_error(PortError::new("PathNotFound"))
        .build();
    let registry = AgentRegistry::new(vec![Arc::new(broken)], platform(), BTreeSet::new());

    registry.refresh().await;

    let notices = registry.notices();
    let notice = notices.get("codex").expect("codex 该有一条 notice");
    // 摘要是端口边界压好的类型名，不含本机路径这类正文信息。
    assert_eq!(notice.detail.as_deref(), Some("PathNotFound"));
    assert!(
        !notice
            .detail
            .as_deref()
            .unwrap_or_default()
            .contains("/Users")
    );
}
