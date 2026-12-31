//! `OutletContext` 与 `OutletStatus` 这两个值类型的用例：相等性、哈希、`Debug` 形状、
//! 默认值。
//!
//! 其中两条钉的是「clock 不是值的一部分」：它不进相等性、不进哈希、也不进 `Debug`。
//! 要时钟的用例跑在 `#[tokio::test(start_paused = true)]` 的虚拟时间里。

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::domain::{QuotaError, QuotaErrorKind};
use quotanest_core::ports::{Clock, OutletContext, OutletStatus, PortError};
use quotanest_core::testing::TokioClock;

/// 用同一个 hasher 算两次，比对哈希是否一致。
fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn utc(year: i32, month: u32, day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

/// 每个上下文各自新建一个时钟。
fn clock() -> Arc<dyn Clock> {
    Arc::new(TokioClock::new(utc(2026, 9, 18)))
}

fn context_with_config(token: &str, config: BTreeMap<String, String>) -> OutletContext {
    OutletContext {
        config,
        ..OutletContext::new("s1", "n1", token, clock())
    }
}

fn relay(value: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("relay".to_string(), value.to_string())])
}

// ------------------------------------------------------------ OutletContext

/// `OutletContext equality` / 「same fields including config map are equal」。
/// 两个上下文各持有**不同的** clock 实例，照样相等——clock 是协作者，不是值的一部分。
#[tokio::test(start_paused = true)]
async fn outlet_context_same_fields_including_config_are_equal() {
    let a = context_with_config("t1", relay("x"));
    let b = context_with_config("t1", relay("x"));
    assert_eq!(a, b);
    assert_eq!(hash_of(&a), hash_of(&b));
}

/// `OutletContext equality` / 「differing config are not equal」。
#[tokio::test(start_paused = true)]
async fn outlet_context_differing_config_are_not_equal() {
    let a = context_with_config("t1", relay("x"));
    let b = context_with_config("t1", relay("y"));
    assert_ne!(a, b);
}

/// `OutletContext equality` / 「differing token are not equal」。
#[tokio::test(start_paused = true)]
async fn outlet_context_differing_token_are_not_equal() {
    let a = OutletContext::new("s1", "n1", "t1", clock());
    let b = OutletContext::new("s1", "n1", "t2", clock());
    assert_ne!(a, b);
}

/// clock 不进 `Debug`：它不是值的一部分，而且 `Arc<dyn Clock>` 本来也没有 `Debug`。
#[tokio::test(start_paused = true)]
async fn outlet_context_debug_omits_clock() {
    let context = context_with_config("t1", relay("x"));
    assert_eq!(
        format!("{context:?}"),
        r#"OutletContext(serverId: s1, serverName: n1, token: t1, config: {"relay": "x"})"#
    );
}

// ------------------------------------------------------------- OutletStatus

/// `OutletStatus equality` / 「same fields are equal」。
#[test]
fn outlet_status_same_fields_are_equal() {
    let make = || OutletStatus {
        connections: 2,
        last_success_at: Some(utc(2026, 9, 18)),
        ..OutletStatus::new("lan")
    };
    let (a, b) = (make(), make());
    assert_eq!(a, b);
    assert_eq!(hash_of(&a), hash_of(&b));
}

/// `OutletStatus equality` / 「differing error are not equal」。
#[test]
fn outlet_status_differing_error_are_not_equal() {
    let a = OutletStatus {
        error: Some("timeout".to_string()),
        ..OutletStatus::new("lan")
    };
    let b = OutletStatus {
        error: Some("refused".to_string()),
        ..OutletStatus::new("lan")
    };
    assert_ne!(a, b);
}

/// `OutletStatus::new` 的默认值：0 连接、没成功过、没出错。
#[test]
fn outlet_status_has_quiet_defaults() {
    let status = OutletStatus::new("lan");
    assert_eq!(status.outlet_id, "lan");
    assert_eq!(status.connections, 0);
    assert!(status.last_success_at.is_none());
    assert!(status.error.is_none());
    assert_eq!(
        format!("{status:?}"),
        "OutletStatus(outletId: lan, connections: 0, lastSuccessAt: None, error: None)"
    );
}

/// 端口错误只带类型名级别的摘要，没地方塞路径——隐私靠模型不靠过滤。
#[test]
fn port_error_carries_only_a_static_summary() {
    let error = PortError::new("PathNotFound");
    assert_eq!(error.to_string(), "PortError(PathNotFound)");
    // 领域层的 QuotaError 才是面向用户的分类，两者不混用。
    assert_eq!(
        QuotaError::with_detail(QuotaErrorKind::EngineFailed, error.summary).to_string(),
        "QuotaError(engineFailed: PathNotFound)"
    );
}
