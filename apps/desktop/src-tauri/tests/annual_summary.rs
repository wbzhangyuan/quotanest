use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_collector::outlets::lan::{LanOutlet, SanitizedUsageEvent, hash_usage_token};
use quotanest_collector::store::sqlite_store::{SqliteStore, SqliteStoreOptions};
use quotanest_core::domain::UsageEvent;
use quotanest_core::ports::{Outlet, OutletContext, Store};
use quotanest_core::testing::{FixedClock, fixtures::t0};
use quotanest_desktop::annual_summary::{
    AnnualCache, AnnualQuery, UsageAnnualResponse, aggregate_annual_sanitized,
    aggregate_annual_usage, available_years_from_bounds, merge_sanitized_events, merge_time_bounds,
    resolve_usage_annual, year_bounds_utc,
};
use quotanest_desktop::lan_peers::{
    LanPeerUpsert, StoredLanPeer, fetch_peer_annual, load_peers_from_path, probe_peer,
    remove_peer_in_path, upsert_peer_in_path, validate_lan_host,
};
use quotanest_desktop::platform::save_usage_image;

fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
}

fn event(
    vendor: &str,
    model: &str,
    session_id: Option<&str>,
    key: &str,
    at: DateTime<Utc>,
    tokens: [u64; 4],
) -> UsageEvent {
    UsageEvent {
        source: "/private/should-never-leak.jsonl".into(),
        key: key.into(),
        session_id: session_id.map(str::to_string),
        at,
        vendor: vendor.into(),
        model: model.into(),
        input: tokens[0],
        output: tokens[1],
        cache_read: tokens[2],
        cache_write: tokens[3],
    }
}

#[test]
fn year_bounds_respect_application_timezone_and_reject_invalid_inputs() {
    // Asia/Taipei (UTC+8): 2026-01-01 00:00+08 == 2025-12-31 16:00Z
    let (start, end, _zone, label) = year_bounds_utc(2026, Some("Asia/Taipei")).unwrap();
    assert_eq!(label, "Asia/Taipei");
    assert_eq!(start, utc(2025, 12, 31, 16, 0));
    assert_eq!(end, utc(2026, 12, 31, 16, 0));

    assert!(year_bounds_utc(1969, Some("UTC")).is_err());
    assert!(year_bounds_utc(2101, Some("UTC")).is_err());
    assert!(year_bounds_utc(2026, Some("Mars/Olympus")).is_err());
}

#[test]
fn aggregate_computes_streaks_sessions_night_focus_and_excludes_private_fields() {
    let (_start, _end, zone, label) = year_bounds_utc(2026, Some("Asia/Taipei")).unwrap();
    let events = vec![
        // 2026-02-04 00:30+08 (UTC 2026-02-03 16:30) — 凌晨 0h
        event(
            "codex",
            "gpt-5",
            Some("s1"),
            "k1",
            utc(2026, 2, 3, 16, 30),
            [100, 20, 800, 80],
        ),
        // 2026-02-04 01:40+08 — 凌晨 1h
        event(
            "codex",
            "gpt-5",
            Some("s1"),
            "k2",
            utc(2026, 2, 3, 17, 40),
            [100, 20, 800, 80],
        ),
        // 2026-02-04 02:50+08 — 凌晨 2h
        event(
            "codex",
            "gpt-5",
            Some("s1"),
            "k3",
            utc(2026, 2, 3, 18, 50),
            [100, 20, 800, 80],
        ),
        // 2026-02-04 04:10+08 — 凌晨 4h（凑齐 4 个凌晨小时 => 通宵 +1）
        event(
            "codex",
            "gpt-5",
            Some("s1"),
            "k4",
            utc(2026, 2, 3, 20, 10),
            [100, 20, 800, 80],
        ),
        // 2026-02-05 01:00+08 — 连续熬夜第 2 夜，且连续活跃第 2 天
        event(
            "claude",
            "claude-opus-4-6",
            Some("s2"),
            "k5",
            utc(2026, 2, 4, 17, 0),
            [50, 10, 400, 40],
        ),
        // 2026-02-06 22:00+08 — 连续活跃第 3 天，峰值日 + 22:00 峰值小时 + 90 分钟连续专注
        event(
            "codex",
            "gpt-5",
            Some("s3"),
            "k6",
            utc(2026, 2, 6, 14, 0),
            [500, 100, 4000, 400],
        ),
        event(
            "codex",
            "gpt-5",
            Some("s3"),
            "k7",
            utc(2026, 2, 6, 14, 25),
            [500, 100, 4000, 400],
        ),
        event(
            "antigravity",
            "gemini-3.5-pro",
            None,
            "k8",
            utc(2026, 2, 6, 14, 50),
            [500, 100, 4000, 400],
        ),
        event(
            "antigravity",
            "gemini-3.5-pro",
            None,
            "k9",
            utc(2026, 2, 6, 15, 15),
            [500, 100, 4000, 400],
        ),
        event(
            "antigravity",
            "gemini-3.5-pro",
            None,
            "k10",
            utc(2026, 2, 6, 15, 30),
            [500, 100, 4000, 400],
        ),
        // 跨到 2027 年的事件（2027-01-01 00:10+08 == 2026-12-31 16:10Z），应被过滤
        event(
            "codex",
            "gpt-5",
            Some("s4"),
            "k11",
            utc(2026, 12, 31, 16, 10),
            [9999, 0, 0, 0],
        ),
    ];

    let bounds = Some((utc(2025, 6, 1, 0, 0), utc(2026, 12, 31, 16, 10)));
    let years = available_years_from_bounds(bounds, &zone, 2026);
    assert_eq!(years, vec![2027, 2026, 2025]);

    let summary = aggregate_annual_usage(2026, &zone, label, years, &events, None);
    assert_eq!(summary.year, 2026);
    assert_eq!(summary.first_day.as_deref(), Some("2026-02-04"));
    assert_eq!(summary.last_day.as_deref(), Some("2026-02-06"));
    assert_eq!(summary.active_days, 3);
    assert_eq!(summary.longest_streak_days, 3);
    assert_eq!(summary.turn_count, 10);
    // s1, s2, s3 + 3 条无 session_id 按 key 计 = 6 个独立会话
    assert_eq!(summary.session_count, 6);
    assert_eq!(summary.all_nighter_count, 1);
    assert_eq!(summary.longest_late_night_streak, 2);
    assert_eq!(summary.peak_day.as_deref(), Some("2026-02-06"));
    assert_eq!(summary.peak_day_tokens, 25_000);
    assert_eq!(summary.peak_hour, Some(22));
    assert_eq!(summary.longest_focus_minutes, 90);
    assert_eq!(summary.vendors.len(), 3);
    assert_eq!(summary.vendors[0].vendor, "antigravity");
    assert_eq!(summary.vendors[1].vendor, "codex");
    assert_eq!(summary.vendors[2].vendor, "claude");
    assert_eq!(summary.daily.len(), 3);
    assert_eq!(summary.monthly_models.len(), 3);
    assert!(summary.monthly_models.iter().all(|m| m.month == 2));

    // 确认序列化结果绝对不含私有来源路径或原始会话 ID
    let serialized = serde_json::to_string(&summary).unwrap();
    assert!(!serialized.contains("should-never-leak"));
    assert!(!serialized.contains("\"s1\""));
}

#[test]
fn resolve_usage_annual_skips_computation_when_revision_matches() {
    let mut called = false;
    let unchanged = resolve_usage_annual(Some("7.3"), "7.3".into(), || {
        called = true;
        unreachable!("修订号一致时不应触发重算");
    });
    assert!(!called);
    assert!(matches!(unchanged, UsageAnnualResponse::Unchanged { revision } if revision == "7.3"));

    let (_s, _e, zone, label) = year_bounds_utc(2026, Some("UTC")).unwrap();
    let changed = resolve_usage_annual(Some("7.2"), "7.3".into(), || {
        called = true;
        aggregate_annual_usage(2026, &zone, label, vec![2026], &[], None)
    });
    assert!(called);
    assert!(
        matches!(changed, UsageAnnualResponse::Changed { revision, summary } if revision == "7.3" && summary.total_tokens == 0)
    );
}

#[test]
fn save_usage_image_validates_png_signature_and_preserves_existing_files() {
    let dir = tempfile::tempdir().unwrap();
    // 最小合法 PNG 魔数 + 占位负载（base64）
    // "\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR" => "iVBORw0KGgoAAAANSUhEUg=="
    let valid_png_b64 = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUg==";
    let first = save_usage_image(dir.path(), valid_png_b64, Some(2026)).unwrap();
    let second = save_usage_image(dir.path(), "iVBORw0KGgoAAAANSUhEUg==", Some(2026)).unwrap();
    assert_ne!(first, second);
    assert!(first.contains("QuotaNest-Annual-2026-"));
    assert!(first.ends_with(".png"));
    assert!(
        std::fs::read(&first)
            .unwrap()
            .starts_with(b"\x89PNG\r\n\x1a\n")
    );

    // 非 PNG 内容应被拒绝
    assert!(save_usage_image(dir.path(), "SGVsbG8gd29ybGQ=", Some(2026)).is_err());
    // 非法 base64 应被拒绝
    assert!(save_usage_image(dir.path(), "@@@invalid@@@", Some(2026)).is_err());
    // 不存在的目录应报错
    assert!(save_usage_image(&dir.path().join("missing"), valid_png_b64, Some(2026)).is_err());
}

#[test]
fn validate_lan_host_restricts_to_private_tailscale_loopback_and_local_hosts() {
    for allowed in [
        "127.0.0.1",
        "localhost",
        "192.168.1.100",
        "10.0.0.5",
        "172.16.8.9",
        "100.64.12.34",
        "::1",
        "fc00::1",
        "office-workstation.local",
    ] {
        assert!(
            validate_lan_host(allowed).is_ok(),
            "应当放行局域网/回环地址：{allowed}"
        );
    }

    for rejected in [
        "",
        "   ",
        "8.8.8.8",
        "1.1.1.1",
        "example.com",
        "192.168.1.100/usage-events",
        "192.168.1.100?x=1",
        "user@192.168.1.100",
    ] {
        assert!(
            validate_lan_host(rejected).is_err(),
            "应当拒绝非局域网或非法地址：{rejected}"
        );
    }
}

#[test]
fn lan_peer_store_persists_without_exposing_token_and_prevents_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lan-peers.json");

    let list = upsert_peer_in_path(
        &path,
        LanPeerUpsert {
            id: None,
            name: "Office-PC".into(),
            host: "192.168.1.100".into(),
            port: 47830,
            token: Some("secret-token-123".into()),
            enabled: Some(true),
        },
    )
    .unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Office-PC");
    assert!(list[0].has_token);
    let info_json = serde_json::to_string(&list).unwrap();
    assert!(!info_json.contains("secret-token-123"));

    // 重复地址与端口应被拒绝
    assert!(
        upsert_peer_in_path(
            &path,
            LanPeerUpsert {
                id: None,
                name: "重复设备".into(),
                host: "192.168.1.100".into(),
                port: 47830,
                token: Some("another".into()),
                enabled: Some(true),
            },
        )
        .is_err()
    );

    // 编辑时不传 token 应保留原令牌
    let peer_id = list[0].id.clone();
    let updated = upsert_peer_in_path(
        &path,
        LanPeerUpsert {
            id: Some(peer_id.clone()),
            name: "Office-Workstation".into(),
            host: "192.168.1.100".into(),
            port: 47830,
            token: None,
            enabled: Some(false),
        },
    )
    .unwrap();
    assert_eq!(updated[0].name, "Office-Workstation");
    assert!(!updated[0].enabled);
    let stored = load_peers_from_path(&path).unwrap();
    assert_eq!(stored[0].token, "secret-token-123");

    // 移除设备
    let after_remove = remove_peer_in_path(&path, &peer_id).unwrap();
    assert!(after_remove.is_empty());
}

#[test]
fn merge_sanitized_events_deduplicates_across_devices_and_keeps_larger_total() {
    let (_start, _end, zone, label) = year_bounds_utc(2026, Some("Asia/Taipei")).unwrap();
    let local = vec![
        event(
            "codex",
            "gpt-5",
            Some("shared-session"),
            "shared-key",
            utc(2026, 5, 1, 10, 0),
            [100, 20, 300, 0],
        ),
        event(
            "codex",
            "gpt-5",
            Some("mac-only"),
            "mac-key",
            utc(2026, 5, 2, 10, 0),
            [50, 10, 0, 0],
        ),
    ];
    let remote = vec![
        // 同键但更高总量，应覆盖较小那份且不重复计数
        SanitizedUsageEvent {
            k: hash_usage_token("shared-key"),
            s: Some(hash_usage_token("shared-session")),
            t: utc(2026, 5, 1, 10, 0).timestamp_micros(),
            v: "codex".into(),
            m: "gpt-5".into(),
            i: 200,
            o: 40,
            r: 600,
            w: 10,
        },
        // 远端独有事件，应被合并
        SanitizedUsageEvent {
            k: hash_usage_token("win-key"),
            s: Some(hash_usage_token("win-session")),
            t: utc(2026, 5, 3, 12, 0).timestamp_micros(),
            v: "antigravity".into(),
            m: "gemini-2.5-pro".into(),
            i: 500,
            o: 100,
            r: 0,
            w: 0,
        },
    ];

    let merged = merge_sanitized_events(&local, &[remote.as_slice()]);
    assert_eq!(merged.len(), 3);
    let summary =
        aggregate_annual_sanitized(2026, &zone, label, vec![2026], &merged, None, 2, Vec::new());
    // 850 (upgraded shared) + 60 (mac) + 600 (win) = 1510
    assert_eq!(summary.total_tokens, 1_510);
    assert_eq!(summary.active_days, 3);
    assert_eq!(summary.session_count, 3);
    assert_eq!(summary.merged_device_count, 2);

    let bounds = merge_time_bounds(vec![
        Some((utc(2026, 2, 1, 0, 0), utc(2026, 5, 2, 0, 0))),
        Some((utc(2025, 12, 1, 0, 0), utc(2026, 12, 31, 0, 0))),
    ]);
    assert_eq!(
        bounds,
        Some((utc(2025, 12, 1, 0, 0), utc(2026, 12, 31, 0, 0)))
    );
}

#[tokio::test]
async fn lan_outlet_usage_events_supports_auth_sanitization_and_revision_cache() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FixedClock::new(t0()));
    let store = Arc::new(
        SqliteStore::open(SqliteStoreOptions::new(
            dir.path().join("store.sqlite"),
            clock.clone(),
        ))
        .unwrap(),
    );
    let sample = event(
        "codex",
        "gpt-5",
        Some("raw-secret-session-id"),
        "win-evt-1",
        utc(2026, 8, 15, 8, 0),
        [1000, 200, 5000, 50],
    );
    store.record_usage(&[sample]);

    let outlet = LanOutlet::with_store(Arc::clone(&store));
    let context = OutletContext {
        config: BTreeMap::from([
            ("port".into(), "0".into()),
            ("discovery".into(), "false".into()),
        ]),
        ..OutletContext::new(
            "peer-test",
            "Peer-Test",
            "lan-secret-token",
            Arc::new(FixedClock::new(t0())),
        )
    };
    outlet.start(context).await.unwrap();
    let port = outlet.bound_port().unwrap();

    let start = utc(2026, 1, 1, 0, 0);
    let end = utc(2027, 1, 1, 0, 0);

    // 1. 错误令牌应被 403 拒绝
    let bad_probe = probe_peer("127.0.0.1", port, "wrong-token", start, end).await;
    assert!(!bad_probe.ok);
    assert!(bad_probe.message.contains("令牌"));

    // 2. 正确令牌探测成功且返回事件数
    let ok_probe = probe_peer("127.0.0.1", port, "lan-secret-token", start, end).await;
    assert!(ok_probe.ok);
    assert_eq!(ok_probe.server_name.as_deref(), Some("Peer-Test"));
    assert_eq!(ok_probe.event_count, Some(1));

    // 3. 首次拉取获得脱敏事件，绝不泄露原始路径或明文会话 ID
    let peer = StoredLanPeer {
        id: "peer-peer-test".into(),
        name: "Office-PC".into(),
        host: "127.0.0.1".into(),
        port,
        token: "lan-secret-token".into(),
        enabled: true,
    };
    let first = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(first.status.status, "online");
    assert_eq!(first.events.len(), 1);
    let dumped = serde_json::to_string(&first.events.iter().collect::<Vec<_>>()).unwrap();
    assert!(!dumped.contains("should-never-leak"));
    assert!(!dumped.contains("raw-secret-session-id"));
    assert_eq!(
        first.events.iter().next().unwrap().k,
        hash_usage_token("win-evt-1")
    );

    // 4. 第二次拉取命中修订号缓存（Unchanged），仍返回 online 与完整缓存事件
    let second = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(second.status.status, "online");
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.revision_part, first.revision_part);

    assert!(second.events.shares_prefix(&first.events));
    let rows: Vec<_> = (0..8193)
        .map(|n| {
            event(
                "codex",
                "gpt",
                Some("shared"),
                &format!("k-{n}"),
                utc(2026, 1, 1, 0, 0),
                [1, 0, 0, 0],
            )
        })
        .collect();
    store.record_usage(&rows);
    let paged = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(paged.status.status, "online");
    assert_eq!(paged.events.len(), 8194);
    assert!(paged.events.shares_prefix(&first.events));
    assert_eq!(
        paged
            .events
            .iter()
            .map(|e| &e.k)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        8194
    );
    let local_dir = tempfile::tempdir().unwrap();
    let local = SqliteStore::open(SqliteStoreOptions::new(
        local_dir.path().join("store.sqlite"),
        clock.clone(),
    ))
    .unwrap();
    let mut cache = AnnualCache::default();
    let (_, _, zone, label) = year_bounds_utc(2026, Some("UTC")).unwrap();
    let query = || AnnualQuery {
        year: 2026,
        zone: &zone,
        label: label.clone(),
        start,
        end,
        vendors: None,
        available_years: vec![2026],
    };
    let (_, read) = cache.update(&local, query(), std::slice::from_ref(&first));
    assert_eq!(read, 1);
    let (delta, read) = cache.update(&local, query(), std::slice::from_ref(&paged));
    assert_eq!(read, 8193);
    let all: Vec<_> = paged.events.iter().cloned().collect();
    assert_eq!(
        delta,
        aggregate_annual_sanitized(
            2026,
            &zone,
            label.clone(),
            vec![2026],
            &all,
            None,
            2,
            vec![paged.status.clone()]
        )
    );
    let mut conflicting = rows[0].clone();
    conflicting.input = 100;
    local.record_usage(&[conflicting]);
    let (corrected, _) = cache.update(&local, query(), std::slice::from_ref(&paged));
    assert_eq!(corrected.total_tokens, delta.total_tokens + 99);
    assert_eq!(corrected.turn_count, delta.turn_count);
    outlet.stop().await.unwrap();
    let offline = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(offline.status.status, "cached");
    assert!(offline.events.shares_prefix(&paged.events));
    let other = fetch_peer_annual(
        StoredLanPeer {
            token: "other".into(),
            ..peer
        },
        start,
        end,
    )
    .await;
    assert!(other.events.is_empty());
}

#[test]
fn legacy_codex_identity_ignores_drive_and_home_but_keeps_session_and_ordinal() {
    for kind in ["c", "n"] {
        let mac = event(
            "codex",
            "gpt",
            Some("s"),
            &format!("{kind}:/Users/me/rollout-a.jsonl:42"),
            utc(2026, 1, 1, 0, 0),
            [2, 0, 0, 0],
        );
        let mut win = mac.clone();
        win.key = format!(r"{kind}:D:\logs\rollout-a.jsonl:42");
        win.input = 5;
        let remote = [SanitizedUsageEvent::from(&win)];
        let merged = merge_sanitized_events(std::slice::from_ref(&mac), &[&remote]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].i, 5);
        win.session_id = Some("different".into());
        assert_ne!(
            SanitizedUsageEvent::from(&mac).k,
            SanitizedUsageEvent::from(&win).k
        );
    }
}

#[test]
fn annual_delta_matches_full_after_backfill_correction_and_withdrawal() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        SqliteStore::open(SqliteStoreOptions::new(
            dir.path().join("store.sqlite"),
            Arc::new(FixedClock::new(t0())),
        ))
        .unwrap()
    };
    let store = open();
    let mut cache = AnnualCache::default();
    let mut verify =
        |store: &SqliteStore, year, tz: &str, filter: Option<&[String]>, expected_read| {
            let (start, end, zone, label) = year_bounds_utc(year, Some(tz)).unwrap();
            let years = vec![2026, 2025];
            let (result, read) = cache.update(
                store,
                AnnualQuery {
                    year,
                    zone: &zone,
                    label: label.clone(),
                    start,
                    end,
                    vendors: filter,
                    available_years: years.clone(),
                },
                &[],
            );
            let all = store.usage_events_between(start, end);
            let full = aggregate_annual_usage(year, &zone, label, years, &all, filter);
            assert_eq!(result, full);
            assert_eq!(read, expected_read);
            result
        };
    let make = |k: &str, h, m| {
        event(
            "codex",
            "gpt",
            Some("session"),
            k,
            utc(2026, 1, 1, h, m),
            [100, 2, 47, 3],
        )
    };
    store.record_usage(&[make("a", 0, 0), make("b", 1, 0)]);
    verify(&store, 2026, "UTC", None, 2);
    store.record_usage(&[make("bridge", 0, 30)]);
    assert_eq!(
        verify(&store, 2026, "UTC", None, 1).longest_focus_minutes,
        60
    );
    store.record_usage(&[make("bridge", 0, 30)]);
    verify(&store, 2026, "UTC", None, 0);
    let mut correction = make("b", 3, 0);
    correction.input = 101;
    store.record_usage(&[correction]);
    assert_eq!(
        verify(&store, 2026, "UTC", None, 3).longest_focus_minutes,
        30
    );
    let mut other = make("other", 4, 0);
    other.vendor = "claude".into();
    other.source = "other".into();
    store.record_usage(&[other]);
    verify(&store, 2026, "UTC", None, 1);
    verify(&store, 2026, "UTC", Some(&["codex".into()]), 4);
    verify(&store, 2025, "America/New_York", None, 4);
    verify(&store, 2026, "America/New_York", None, 0);
    verify(&store, 2026, "UTC", None, 4);
    store.forget_source("other");
    verify(&store, 2026, "UTC", None, 3);
    let second = open();
    assert_ne!(second.snapshot_revision(), store.snapshot_revision());
    second.record_usage(&[make("external", 5, 30)]);
    verify(&store, 2026, "UTC", None, 4);
    verify(&second, 2026, "UTC", None, 4);
}

#[tokio::test]
#[ignore = "手动容量验收，使用独立临时账本"]
async fn annual_large_ledger_delta() {
    use std::time::Instant;
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(SqliteStoreOptions::new(
        dir.path().join("store.sqlite"),
        Arc::new(FixedClock::new(t0())),
    ))
    .unwrap();
    let mut cache = AnnualCache::default();
    let (start, end, zone, label) = year_bounds_utc(2026, Some("UTC")).unwrap();
    let query = || AnnualQuery {
        year: 2026,
        zone: &zone,
        label: label.clone(),
        start,
        end,
        vendors: None,
        available_years: vec![2026],
    };
    let make = |i: i64| {
        event(
            "codex",
            "gpt-5",
            Some("one"),
            &format!("key-{i}"),
            start + chrono::TimeDelta::seconds(i * 60),
            [100, 12, 49, 0],
        )
    };
    for batch in 0..34 {
        let rows: Vec<_> = (batch * 10000..(batch + 1) * 10000).map(make).collect();
        store.record_usage(&rows);
    }
    let t = Instant::now();
    let (base, read) = cache.update(&store, query(), &[]);
    let cold = t.elapsed();
    assert_eq!(read, 340000);
    store.record_usage(&[make(340000)]);
    let t = Instant::now();
    let (delta, read) = cache.update(&store, query(), &[]);
    let warm = t.elapsed();
    assert_eq!(read, 1);
    assert_eq!(base.total_tokens + 161, delta.total_tokens);
    let full = aggregate_annual_usage(
        2026,
        &zone,
        label,
        vec![2026],
        &store.usage_events_between(start, end),
        None,
    );
    assert_eq!(delta, full);
    let outlet = LanOutlet::with_store(Arc::new(store));
    outlet
        .start(OutletContext {
            config: BTreeMap::from([
                ("port".into(), "0".into()),
                ("discovery".into(), "false".into()),
            ]),
            ..OutletContext::new(
                "capacity",
                "test",
                "local-only",
                Arc::new(FixedClock::new(t0())),
            )
        })
        .await
        .unwrap();
    let peer = StoredLanPeer {
        id: "capacity".into(),
        name: "test".into(),
        host: "127.0.0.1".into(),
        port: outlet.bound_port().unwrap(),
        token: "local-only".into(),
        enabled: true,
    };
    let t = Instant::now();
    let result = fetch_peer_annual(peer, start, end).await;
    assert_eq!(result.status.status, "online");
    assert_eq!(result.events.len(), 340001);
    assert_eq!(
        result
            .events
            .iter()
            .map(|e| e.i + e.o + e.r + e.w)
            .sum::<u64>(),
        full.total_tokens
    );
    let bytes: usize = result
        .events
        .iter()
        .map(|r| serde_json::to_vec(r).unwrap().len() + 1)
        .sum();
    assert!(bytes > 48 * 1024 * 1024);
    eprintln!(
        "loopback={:?} bytes={bytes} records={}",
        t.elapsed(),
        result.events.len()
    );
    outlet.stop().await.unwrap();
    eprintln!(
        "cold={cold:?} delta={warm:?} rows={read} total={}",
        delta.total_tokens
    );
}

#[test]
fn png_size_is_checked_after_decoding() {
    let dir = tempfile::tempdir().unwrap();
    let limit: usize = 8 * 1024 * 1024;
    let mut data = String::from("iVBORw0KGgoA");
    data.push_str(&"A".repeat((limit * 8).div_ceil(6) - data.len()));
    let path = save_usage_image(dir.path(), &data, Some(2026)).unwrap();
    assert_eq!(std::fs::metadata(path).unwrap().len(), limit as u64);
    data.push('A');
    assert!(
        save_usage_image(dir.path(), &data, Some(2026))
            .unwrap_err()
            .contains("8 MB")
    );
}

#[tokio::test]
async fn broken_second_page_cannot_publish_partial_snapshot_and_restart_replaces_old_data() {
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = StoredLanPeer {
        id: "partial".into(),
        name: "partial".into(),
        host: "127.0.0.1".into(),
        port: server.local_addr().unwrap().port(),
        token: "fixture".into(),
        enabled: true,
    };
    let start = utc(2026, 1, 1, 0, 0);
    let end = utc(2027, 1, 1, 0, 0);
    let serve = tokio::spawn(async move {
        for step in 0..4 {
            let (mut socket, _) = server.accept().await.unwrap();
            let mut buffer = [0; 4096];
            let n = socket.read(&mut buffer).await.unwrap();
            let request = String::from_utf8_lossy(&buffer[..n]);
            if step == 2 {
                assert!(request.contains("cursor=2"));
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n{")
                    .await
                    .unwrap();
                continue;
            }
            let (generation, revision, through, next) = match step {
                0 => ("epoch1", "rev1", 1, None),
                1 => ("epoch1", "rev2", 2, Some(2)),
                _ => ("epoch2", "rev3", 1, None),
            };
            let body=json!({"kind":"page","generation":generation,"revision":revision,"through":through,"nextCursor":next,
                "serverName":"fixture","minAtUs":null,"maxAtUs":null,
                "events":[{"k":format!("event-{step}"),"v":"codex","m":"gpt","t":start.timestamp_micros(),"i":step+1,"o":0,"r":0,"w":0}]}).to_string();
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        }
    });
    let first = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(first.status.status, "online");
    let interrupted = fetch_peer_annual(peer.clone(), start, end).await;
    assert_eq!(interrupted.status.status, "cached");
    assert_eq!(interrupted.events.len(), 1);
    assert_eq!(interrupted.events.iter().next().unwrap().i, 1);
    let restarted = fetch_peer_annual(peer, start, end).await;
    assert_eq!(restarted.status.status, "online");
    assert_eq!(restarted.events.len(), 1);
    assert_eq!(restarted.events.iter().next().unwrap().i, 4);
    serve.await.unwrap();
}
