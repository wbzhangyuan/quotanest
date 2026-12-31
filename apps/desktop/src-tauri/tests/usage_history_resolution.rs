//! `usage_history` 命令比对逻辑的用例：`resolve_usage_history` 是不依赖
//! `AppHandle` 的纯函数（`src/types.rs`），放集成测试而不是 `src/` 里的
//! `#[cfg(test)]`——桌面壳的 `cfg` 判断只准出现在 `platform.rs`，见 AGENTS.md。

use std::cell::Cell;

use quotanest_desktop::types::{
    MAX_KNOWN_REVISION_LEN, UsageHistoryResponse, resolve_usage_history, sanitize_known_revision,
};
use quotanest_protocol::models::TokenBucket;

fn bucket() -> TokenBucket {
    TokenBucket {
        start: "2026-09-23T00:00:00.000000Z".parse().unwrap(),
        vendor: "claude".to_string(),
        model: "m".to_string(),
        input: 1,
        output: 0,
        cache_read: 0,
        cache_write: 0,
    }
}

/// 已知修订号令牌与当前相同：返回 `Unchanged`，且读桶闭包一次都不该被调用。
#[test]
fn same_revision_is_unchanged_and_skips_reading_buckets() {
    let called = Cell::new(false);
    let response = resolve_usage_history(Some("7.0"), "7.0".to_string(), || {
        called.set(true);
        Vec::new()
    });
    assert_eq!(
        response,
        UsageHistoryResponse::Unchanged {
            revision: "7.0".to_string()
        }
    );
    assert!(!called.get(), "修订号没变，不该读桶");
}

/// 已知修订号令牌与当前不同（含前端没传的情况）：返回 `Changed`，带上读桶闭包的结果。
#[test]
fn different_revision_is_changed_and_reads_buckets() {
    let response = resolve_usage_history(Some("6.0"), "7.0".to_string(), || vec![bucket()]);
    assert_eq!(
        response,
        UsageHistoryResponse::Changed {
            revision: "7.0".to_string(),
            buckets: vec![bucket()],
        }
    );

    let response = resolve_usage_history(None, "7.0".to_string(), Vec::new);
    assert_eq!(
        response,
        UsageHistoryResponse::Changed {
            revision: "7.0".to_string(),
            buckets: Vec::new(),
        }
    );
}

/// 超过 64 字节的 `known_revision` 按未传处理：不报错，交给
/// `commands::usage_history` 的调用方在读桶之前先过滤掉，`resolve_usage_history`
/// 收到的是 `None`，照常读一次桶。
#[test]
fn a_known_revision_over_the_length_limit_is_treated_as_not_passed() {
    let huge = "9".repeat(MAX_KNOWN_REVISION_LEN + 1);
    assert_eq!(sanitize_known_revision(Some(huge.clone())), None);

    // 长度恰好等于上限的仍然算合法传入。
    let at_limit = "9".repeat(MAX_KNOWN_REVISION_LEN);
    assert_eq!(
        sanitize_known_revision(Some(at_limit.clone())),
        Some(at_limit)
    );

    let sanitized = sanitize_known_revision(Some(huge));
    let response =
        resolve_usage_history(sanitized.as_deref(), "7.0".to_string(), || vec![bucket()]);
    assert_eq!(
        response,
        UsageHistoryResponse::Changed {
            revision: "7.0".to_string(),
            buckets: vec![bucket()],
        },
        "超长 known_revision 按未传处理，照常读桶"
    );
}

/// 长度上限按字节计，不按字符计：22 个「中」是 66 字节、22 个字符，字节数超过
/// 上限但字符数没有，必须按未传处理。
#[test]
fn a_multi_byte_known_revision_over_the_byte_limit_is_treated_as_not_passed() {
    let value = "中".repeat(22);
    assert_eq!(value.len(), 66);
    assert_eq!(value.chars().count(), 22);
    assert_eq!(sanitize_known_revision(Some(value)), None);
}

#[test]
fn unchanged_histogram_never_reads_or_aggregates_buckets() {
    use quotanest_desktop::types::{UsageHistogramResponse, resolve_usage_histogram};
    assert_eq!(
        resolve_usage_histogram(Some("1.2"), "1.2".into(), || panic!("不应读取")),
        UsageHistogramResponse::Unchanged {
            revision: "1.2".into()
        }
    );
    assert_eq!(
        resolve_usage_histogram(None, "1.2".into(), || vec![7, 9]),
        UsageHistogramResponse::Changed {
            revision: "1.2".into(),
            totals: vec![7, 9]
        }
    );
}
