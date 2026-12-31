use chrono::{DateTime, Utc};
use quotanest_core::domain::usage_histogram::UsageHistogramQuery;
use quotanest_protocol::models::TokenBucket;

fn at(value: &str) -> DateTime<Utc> {
    value.parse().unwrap()
}
fn bucket(value: &str, vendor: &str) -> TokenBucket {
    let mut bucket = TokenBucket::empty(at(value), vendor, "model");
    bucket.input = 1;
    bucket.output = 2;
    bucket.cache_read = 3;
    bucket.cache_write = 4;
    bucket
}

#[test]
fn history_includes_older_months_and_excludes_upper_boundary() {
    let boundaries = [
        "2026-01-01T00:00:00Z",
        "2026-02-01T00:00:00Z",
        "2026-03-01T00:00:00Z",
        "2026-04-01T00:00:00Z",
    ]
    .map(at)
    .to_vec();
    let query = UsageHistogramQuery::new(boundaries, vec!["codex".into()]).unwrap();
    assert_eq!(query.since(), at("2026-01-01T00:00:00Z"));
    assert_eq!(
        query.aggregate(&[
            bucket("2025-12-31T23:45:00Z", "codex"),
            bucket("2026-01-01T00:00:00Z", "codex"),
            bucket("2026-01-10T10:00:00Z", "claude"),
            bucket("2026-03-01T00:00:00Z", "codex"),
            bucket("2026-04-01T00:00:00Z", "codex"),
        ]),
        vec![10, 0, 10]
    );
}

#[test]
fn dst_intervals_and_duplicate_vendor_selection_do_not_double_count() {
    // 美国夏令时切换日两侧的本地零点相隔 23 小时。
    let boundaries = [
        "2026-03-08T05:00:00Z",
        "2026-03-09T04:00:00Z",
        "2026-03-10T04:00:00Z",
    ]
    .map(at)
    .to_vec();
    let values = [
        bucket("2026-03-09T03:45:00Z", "codex"),
        bucket("2026-03-09T04:00:00Z", "claude"),
    ];
    let query = UsageHistogramQuery::new(
        boundaries.clone(),
        vec!["codex".into(), "codex".into(), "claude".into()],
    )
    .unwrap();
    assert_eq!(query.aggregate(&values), vec![10, 10]);
    assert_eq!(
        UsageHistogramQuery::new(boundaries, vec![])
            .unwrap()
            .aggregate(&values),
        vec![0, 0]
    );
}

#[test]
fn rejects_unordered_oversized_or_excessive_queries() {
    let a = at("2026-01-01T00:00:00Z");
    let b = at("2028-01-01T00:00:00Z");
    for boundaries in [
        vec![],
        vec![a],
        vec![a, a],
        vec![b, a],
        vec![a, b],
        vec![a; 34],
    ] {
        assert!(UsageHistogramQuery::new(boundaries, vec![]).is_err());
    }
}

#[test]
fn token_overflow_saturates_instead_of_wrapping() {
    let mut value = bucket("2026-01-01T00:00:00Z", "codex");
    value.input = u64::MAX;
    let query = UsageHistogramQuery::new(
        vec![at("2026-01-01T00:00:00Z"), at("2026-01-02T00:00:00Z")],
        vec!["codex".into()],
    )
    .unwrap();
    assert_eq!(query.aggregate(&[value]), vec![u64::MAX]);
}

#[test]
fn dashboard_history_preserves_models_and_dimensions_with_exclusive_end() {
    use quotanest_core::domain::usage_histogram::UsageHistoryQuery;
    let query =
        UsageHistoryQuery::new(at("2026-01-01T00:00:00Z"), at("2026-02-01T00:00:00Z")).unwrap();
    let selected = query.select(vec![
        bucket("2025-12-31T23:45:00Z", "codex"),
        bucket("2026-01-01T00:00:00Z", "claude"),
        bucket("2026-01-10T12:00:00Z", "codex"),
        bucket("2026-02-01T00:00:00Z", "codex"),
    ]);
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].vendor, "claude");
    assert_eq!(selected[1].model, "model");
    assert_eq!(
        (
            selected[0].input,
            selected[0].output,
            selected[0].cache_read,
            selected[0].cache_write
        ),
        (1, 2, 3, 4)
    );
    assert!(
        UsageHistoryQuery::new(at("2026-01-01T00:00:00Z"), at("2026-01-01T00:00:00Z")).is_err()
    );
    assert!(
        UsageHistoryQuery::new(at("2026-01-01T00:00:00Z"), at("2028-01-01T00:00:00Z")).is_err()
    );
}
