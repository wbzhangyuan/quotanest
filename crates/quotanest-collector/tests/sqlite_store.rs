//! `SqliteStore` 的用例：八张表的读写、账本的规则、v1 到 v2 与 v2 到 v3 的迁移、从旧 `store.json` 导入、
//! 存档损坏的两种处置。
//!
//! **全是同步用例**：端口方法同步、`rusqlite` 同步、`SqliteStore::open` 也同步，
//! 没有去抖、没有后台任务，也就不需要运行时与虚拟时钟。时钟只在「给尸体起名字」
//! 时用得到，所以一律用钉死的 [`FixedClock`]——同一个时间戳撞名时正好走到
//! 「往后加序号」那条路径。
//!
//! **「重开一次」代替「落一次盘」**：JSON 时代靠 `flush` 断言落盘，SQLite 里每个
//! 方法返回即已提交，所以凡是要验证「真的写进磁盘了」的地方，都是关掉句柄、
//! 对同一个路径再 `open` 一次。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use quotanest_collector::store::sqlite_store::{
    OnCorrupt, SqliteStore, SqliteStoreOptions, StoreError,
};
use quotanest_core::domain::{QuotaSample, UsageEvent};
use quotanest_core::ports::{Clock, ReadOffset, Store};
use quotanest_core::testing::FixedClock;
use quotanest_core::testing::store_contract;
use quotanest_protocol::models::{TokenBucket, UsageReport};
use serde_json::{Value, json};
use tempfile::TempDir;

// ------------------------------------------------------------------ 测试工具

/// 所有用例的「现在」。刻意不落在 15 分钟边界上。
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 12, 7, 0).unwrap()
}

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, 0).unwrap()
}

/// 很早的一个下界，用来「取全部桶」。
fn epoch() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).unwrap()
}

fn clock() -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(now()))
}

fn options(path: &Path) -> SqliteStoreOptions {
    SqliteStoreOptions::new(path, clock())
}

/// 打开一个（必要时新建的）存档。
fn store_at(path: &Path) -> SqliteStore {
    SqliteStore::open(options(path)).expect("打得开")
}

/// 一个临时目录加它里面的 `store.sqlite`。
fn temp() -> (TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("建得出临时目录");
    let path = root.path().join("store.sqlite");
    (root, path)
}

/// 造一条事件；只写这次测试关心的那几个字段。
struct Event {
    source: String,
    key: String,
    session_id: Option<String>,
    at: DateTime<Utc>,
    vendor: String,
    model: String,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Event {
    fn session(mut self, session_id: &str) -> Self {
        self.session_id = Some(session_id.to_string());
        self
    }

    fn vendor(mut self, vendor: &str) -> Self {
        self.vendor = vendor.to_string();
        self
    }

    fn model(mut self, model: &str) -> Self {
        self.model = model.to_string();
        self
    }

    fn input(mut self, input: u64) -> Self {
        self.input = input;
        self
    }

    fn output(mut self, output: u64) -> Self {
        self.output = output;
        self
    }

    fn cache_read(mut self, cache_read: u64) -> Self {
        self.cache_read = cache_read;
        self
    }

    fn cache_write(mut self, cache_write: u64) -> Self {
        self.cache_write = cache_write;
        self
    }

    fn build(self) -> UsageEvent {
        UsageEvent {
            source: self.source,
            key: self.key,
            session_id: self.session_id,
            at: self.at,
            vendor: self.vendor,
            model: self.model,
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
        }
    }
}

/// 默认不带会话 id：账本的规则与会话无关，只有专门验 `session_id` 的用例才填它。
fn event(source: &str, key: &str, at: DateTime<Utc>) -> Event {
    Event {
        source: source.to_string(),
        key: key.to_string(),
        session_id: None,
        at,
        vendor: "claude".to_string(),
        model: "opus".to_string(),
        input: 0,
        output: 0,
        cache_read: 0,
        cache_write: 0,
    }
}

/// 把账本里的桶摊平成可直接比较的映射：桶键 → 四个计数。
fn snapshot_of(store: &SqliteStore) -> BTreeMap<String, [u64; 4]> {
    store
        .token_buckets(epoch())
        .into_iter()
        .map(|bucket| {
            (
                format!("{}|{}|{}", bucket.vendor, bucket.model, bucket.start),
                [
                    bucket.input,
                    bucket.output,
                    bucket.cache_read,
                    bucket.cache_write,
                ],
            )
        })
        .collect()
}

/// 直接从事件算出「桶应该是什么样」，用来验证不变量：桶恒等于其事件之和。
fn sum_of_events(events: &[UsageEvent]) -> BTreeMap<String, [u64; 4]> {
    let mut sums: BTreeMap<String, [u64; 4]> = BTreeMap::new();
    for e in events {
        let key = format!(
            "{}|{}|{}",
            e.vendor,
            e.model,
            TokenBucket::period_start(e.at)
        );
        let totals = sums.entry(key).or_insert([0; 4]);
        totals[0] += e.input;
        totals[1] += e.output;
        totals[2] += e.cache_read;
        totals[3] += e.cache_write;
    }
    sums.retain(|_, totals| totals.iter().any(|value| *value != 0));
    sums
}

fn total_of(store: &SqliteStore) -> u64 {
    store
        .token_buckets(epoch())
        .iter()
        .map(TokenBucket::total)
        .sum()
}

fn announced_set(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|key| (*key).to_string()).collect()
}

fn write_file(path: &Path, contents: &str) {
    fs::write(path, contents).expect("写得出临时文件");
}

/// 目录里的文件名，已排序。
fn dir_entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("读得出目录")
        .map(|entry| {
            entry
                .expect("读得出条目")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// 目录里叫 `store.json…` 的文件名。导入前后各看一次就知道 JSON 被怎么处置了。
fn json_entries(dir: &Path) -> Vec<String> {
    dir_entries(dir)
        .into_iter()
        .filter(|name| name.starts_with("store.json"))
        .collect()
}

// ============================================================ 读取偏移

/// 没存过时 offset 是 null。
#[test]
fn offset_is_none_before_anything_is_saved() {
    let (_root, path) = temp();
    store_contract::offset_is_none_before_anything_is_saved(&store_at(&path));
}

/// saveOffset 之后 offset 原样读回。
#[test]
fn save_offset_then_read_back_unchanged() {
    let (_root, path) = temp();
    store_contract::save_offset_then_read_back_unchanged(&store_at(&path));
}

/// 再存一次覆盖上一个偏移。
#[test]
fn saving_again_overwrites_the_previous_offset() {
    let (_root, path) = temp();
    store_contract::saving_again_overwrites_the_previous_offset(&store_at(&path));
}

// ============================================================ 额度采样

/// 按 windowId 与 since 过滤，按 observedAt 升序。
#[test]
fn samples_filter_by_window_and_since_sorted_by_observed_at() {
    let (_root, path) = temp();
    store_contract::samples_filter_by_window_and_since_sorted_by_observed_at(&store_at(&path));
}

/// since 排除严格早于它的采样，等于它的保留。
#[test]
fn since_is_an_inclusive_lower_bound_for_samples() {
    let (_root, path) = temp();
    store_contract::since_is_an_inclusive_lower_bound_for_samples(&store_at(&path));
}

/// 采样的五个字段经整数列往返之后一个不差，`resetAt` 为空也照样是空。
#[test]
fn samples_survive_a_round_trip_through_disk() {
    let (_root, path) = temp();
    let written = [
        QuotaSample::new("five_hour@acct", "claude", 42.5, at(9, 0), Some(at(14, 0))),
        QuotaSample::new("five_hour@acct", "claude", 90.25, at(9, 30), None),
    ];
    {
        let store = store_at(&path);
        store.append_quota_samples(&written);
    }

    let reopened = store_at(&path);

    assert_eq!(
        reopened.samples("five_hour@acct", epoch()),
        written.to_vec()
    );
}

// ========================================================== 已宣布事件

/// 一开始是空的。
#[test]
fn announced_starts_empty() {
    let (_root, path) = temp();
    store_contract::announced_starts_empty(&store_at(&path));
}

/// markAnnounced 加键。
#[test]
fn mark_announced_adds_keys() {
    let (_root, path) = temp();
    store_contract::mark_announced_adds_keys(&store_at(&path));
}

/// pruneAnnounced 删掉不在 keep 里的键。
#[test]
fn prune_announced_drops_keys_outside_keep() {
    let (_root, path) = temp();
    store_contract::prune_announced_drops_keys_outside_keep(&store_at(&path));
}

/// 删掉的键不会从磁盘上回来——重开同一个文件再看一次。
#[test]
fn pruned_announced_keys_do_not_come_back_from_disk() {
    let (_root, path) = temp();
    {
        let store = store_at(&path);
        store.mark_announced("a");
        store.mark_announced("b");
        store.prune_announced(&announced_set(&["b"]));
    }

    let reopened = store_at(&path);
    assert_eq!(reopened.announced(), announced_set(&["b"]));
}

// ========================================================== 保留的报告

/// retain 之前 retainedReport 是 null。
#[test]
fn retained_report_is_none_before_retain() {
    let (_root, path) = temp();
    store_contract::retained_report_is_none_before_retain(&store_at(&path));
}

/// retain 之后原样读回。
#[test]
fn retain_then_read_back_unchanged() {
    let (_root, path) = temp();
    store_contract::retain_then_read_back_unchanged(&store_at(&path));
}

/// retain 取代上一份报告。
#[test]
fn retain_replaces_the_previous_report() {
    let (_root, path) = temp();
    store_contract::retain_replaces_the_previous_report(&store_at(&path));
}

// ========================================================= token 账本

/// 一开始是空的。
#[test]
fn ledger_starts_empty() {
    let (_root, path) = temp();
    store_contract::ledger_starts_empty(&store_at(&path));
}

/// `同一批事件喂两次，桶不变`。—— 幂等写这条规则由它钉住。
#[test]
fn feeding_the_same_batch_twice_leaves_the_buckets_unchanged() {
    let (_root, path) = temp();
    store_contract::feeding_the_same_batch_twice_leaves_the_buckets_unchanged(&store_at(&path));
}

/// `同键数值变了，桶按精确增量变化`。—— 增量改桶这条规则由它钉住。
#[test]
fn a_changed_value_on_the_same_key_moves_the_bucket_by_the_exact_delta() {
    let (_root, path) = temp();
    store_contract::a_changed_value_on_the_same_key_moves_the_bucket_by_the_exact_delta(&store_at(
        &path,
    ));
}

/// 同键事件挪到另一个时间段，旧桶减掉、新桶加上。
#[test]
fn moving_an_event_to_another_period_debits_the_old_bucket_and_credits_the_new() {
    let (_root, path) = temp();
    store_contract::moving_an_event_to_another_period_debits_the_old_bucket_and_credits_the_new(
        &store_at(&path),
    );
}

/// 新写入的会话 id 经磁盘往返之后还在。
#[test]
fn a_session_id_survives_a_round_trip_through_disk() {
    let (_root, path) = temp();
    {
        let store = store_at(&path);
        store.record_usage(&[
            event("/a.jsonl", "m:1", at(10, 1))
                .session("sess-1")
                .input(10)
                .build(),
            event("/a.jsonl", "m:2", at(10, 1)).input(3).build(),
        ]);
    }

    let reopened = store_at(&path);

    assert_eq!(
        reopened
            .usage_events()
            .iter()
            .map(|e| (e.key.clone(), e.session_id.clone()))
            .collect::<Vec<_>>(),
        vec![
            ("m:1".to_string(), Some("sess-1".to_string())),
            ("m:2".to_string(), None),
        ]
    );
}

/// 存档修订号是 `"<data_version>.<计数>"` 的字符串令牌，只做相等比较，见
/// `usage_revision` 的实现注释。下面几条用例只关心计数段单调递增，跟运行环境里
/// `PRAGMA data_version` 的起始值无关，所以把它从字符串里切出来再比较。
fn counter_part(revision: &str) -> u64 {
    revision
        .rsplit_once('.')
        .expect("修订号的格式是 <data_version>.<计数>")
        .1
        .parse()
        .expect("计数段是十进制整数")
}

/// 新存档的计数部分从 0 开始，还没有任何一次写事务提交过。
#[test]
fn a_fresh_store_starts_at_revision_zero() {
    let (_root, path) = temp();
    let store = store_at(&path);
    assert_eq!(counter_part(&store.usage_revision()), 0);
}

/// `record_usage` 的一批里有事件被插入或改写，修订号的计数部分加一；整批都没改动事件
/// （原样重读、总和更小或相等的复制品）则不动。
#[test]
fn record_usage_increments_revision_only_when_an_event_changes() {
    let (_root, path) = temp();
    let store = store_at(&path);

    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    assert_eq!(counter_part(&store.usage_revision()), 1);

    // 同一条事件原样重写：账本幂等、桶不动，修订号也不动。
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    assert_eq!(counter_part(&store.usage_revision()), 1, "重复批次不改账本");

    // 空批次不开事务，修订号不动。
    store.record_usage(&[]);
    assert_eq!(counter_part(&store.usage_revision()), 1);
}

/// 探针：另一个文件读到同键、总和更小的一份，事件与桶不变，修订号也不动；
/// 总和更大的一份才让它前进。
#[test]
fn a_smaller_total_leaves_the_revision_alone() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(8)
        .build()]);
    let before = counter_part(&store.usage_revision());

    store.record_usage(&[event("/b.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(2)
        .build()]);
    assert_eq!(
        counter_part(&store.usage_revision()),
        before,
        "总和更小，账本没变"
    );

    store.record_usage(&[event("/c.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(9)
        .build()]);
    assert_eq!(counter_part(&store.usage_revision()), before + 1);
    assert_eq!(total_of(&store), 19);
}

/// `forget_source` 每提交一次事务修订号的计数部分加一，即使该来源本就没有事件。
#[test]
fn forget_source_increments_revision() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    let before = counter_part(&store.usage_revision());

    store.forget_source("/a.jsonl");
    assert_eq!(counter_part(&store.usage_revision()), before + 1);

    // 撤回一个从没写过的来源，事务照样提交一次。
    store.forget_source("/never-seen.jsonl");
    assert_eq!(counter_part(&store.usage_revision()), before + 2);
}

/// 探针：把 `usage_revision` 临时改回只读计数器（去掉 `data_version` 部分）时，
/// 这条用例应该红——本连接的计数器感知不到别的连接往同一份文件写入。
#[test]
fn usage_revision_changes_when_another_connection_commits_a_bucket_row() {
    let (_root, path) = temp();
    let store = store_at(&path);
    let before = store.usage_revision();

    // 绕开 `Store` 端口，用第二个连接往同一份文件的 usage_bucket 插一行并提交，
    // 模拟另一个进程的写入——本连接从没调用过 record_usage。
    let other = rusqlite::Connection::open(&path).expect("打得开同一份文件");
    other
        .execute(
            "INSERT INTO usage_bucket (start_us, vendor, model, input, output, cache_read, cache_write)
             VALUES (?1, 'other-proc', 'm', 1, 0, 0, 0)",
            rusqlite::params![at(11, 0).timestamp_micros()],
        )
        .expect("写得进去");
    drop(other);

    assert_ne!(
        store.usage_revision(),
        before,
        "别的连接提交后，本连接看到的修订号应该变化"
    );
}

/// forgetSource 把该来源的贡献清零，别的来源不受影响。
#[test]
fn forget_source_zeroes_that_sources_contribution_only() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::forget_source_zeroes_that_sources_contribution_only(&store, || {
        store.usage_events()
    });
}

/// 同一次响应被抄进两个文件只算一次，两个来源都撤回才删。
#[test]
fn the_same_key_from_two_sources_is_one_event_until_both_are_forgotten() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::the_same_key_from_two_sources_is_one_event_until_both_are_forgotten(
        &store,
        || store.usage_events(),
    );
}

/// 第二个来源的同键不同值：覆盖、差值进桶、`source` 留首次的。
#[test]
fn a_different_value_from_a_second_source_overwrites_but_keeps_the_first_source() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::a_different_value_from_a_second_source_overwrites_but_keeps_the_first_source(
        &store,
        || store.usage_events(),
    );
}

/// 同键值不同取总和更大的那份：事件连同时间、模型覆盖，桶按差额改。
#[test]
fn a_larger_total_from_a_second_source_replaces_the_event() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::a_larger_total_from_a_second_source_replaces_the_event(&store, || {
        store.usage_events()
    });
}

/// 后读到的总和更小或相等：事件与桶不动，来源照收、空会话 id 照补。
#[test]
fn a_smaller_total_from_a_later_copy_leaves_the_event_and_buckets_alone() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::a_smaller_total_from_a_later_copy_leaves_the_event_and_buckets_alone(
        &store,
        || store.usage_events(),
    );
}

/// 复制品只差 `session_id`：留首次读到的，不算值变化。
#[test]
fn a_copy_differing_only_in_session_id_keeps_the_first_session_id() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::a_copy_differing_only_in_session_id_keeps_the_first_session_id(&store, || {
        store.usage_events()
    });
}

/// 首次为空的 `session_id` 被后读到的补上，桶不动。
#[test]
fn a_missing_session_id_is_filled_by_a_later_copy() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::a_missing_session_id_is_filled_by_a_later_copy(&store, || store.usage_events());
}

/// `n:` 兜底键带路径才不跨文件相撞。
#[test]
fn offset_keys_need_the_path_to_stay_apart() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::offset_keys_need_the_path_to_stay_apart(&store, || store.usage_events());
}

/// 撤回后重读同一个文件，贡献恰好回到原样。
#[test]
fn re_reading_a_forgotten_source_restores_the_exact_contribution() {
    let (_root, path) = temp();
    store_contract::re_reading_a_forgotten_source_restores_the_exact_contribution(&store_at(&path));
}

/// 存档被手工改小过的桶：撤回要减出负数时，`u64` 不能包成天文数字，
/// 而是钉在 0，并且这件事要留痕迹，不能悄悄吞掉。
///
/// 两个来源撞进同一个桶：撤回其中一个时，另一个来源留下的计数要保住，
/// 这样才看得出「只有被减穿的那一格钉到 0」，而不是整个桶被清空表明是巧合。
#[test]
fn forgetting_a_source_with_a_shrunk_bucket_clamps_to_zero_and_notes_it() {
    let (_root, path) = temp();
    {
        let store = store_at(&path);
        store.record_usage(&[
            event("/a.jsonl", "m:1", at(10, 1)).input(10).build(),
            event("/b.jsonl", "m:2", at(10, 1)).output(7).build(),
        ]);
        assert_eq!(store.last_error(), None);
    }

    // 只用裸连接改一个字段，模拟「桶已经比事件历史应有的值小」这种存档被动过手脚
    // 的场景——不牵扯导入，纯粹是撤回本身要扛得住这种输入。
    {
        let conn = rusqlite::Connection::open(&path).expect("打得开裸连接");
        conn.execute("UPDATE usage_bucket SET input = 4", [])
            .expect("改得动桶");
    }

    let store = store_at(&path);
    store.forget_source("/a.jsonl");

    let buckets = store.token_buckets(epoch());
    assert_eq!(buckets.len(), 1, "另一个来源的贡献不该被撤回带走");
    assert_eq!(buckets[0].input, 0, "减穿了要钉在 0，不能包成天文数字");
    assert_eq!(buckets[0].output, 7, "没被撤回的来源计数不该被动");
    assert!(
        store
            .last_error()
            .is_some_and(|error| error.contains("桶减到负数")),
        "减出负数要留痕迹：{:?}",
        store.last_error()
    );
}

/// 随机若干次 record 与 forget 之后，每个桶都等于它的事件之和。
#[test]
fn buckets_always_equal_the_sum_of_their_events_under_random_traffic() {
    let (_root, path) = temp();
    let store = store_at(&path);
    store_contract::buckets_always_equal_the_sum_of_their_events_under_random_traffic(
        &store,
        || store.usage_events(),
    );
}

/// 同名模型跨厂商分属不同的桶。
#[test]
fn the_same_model_name_under_two_vendors_lands_in_different_buckets() {
    let (_root, path) = temp();
    store_contract::the_same_model_name_under_two_vendors_lands_in_different_buckets(&store_at(
        &path,
    ));
}

/// since 是包含下界。
#[test]
fn token_buckets_since_is_an_inclusive_lower_bound() {
    let (_root, path) = temp();
    store_contract::token_buckets_since_is_an_inclusive_lower_bound(&store_at(&path));
}

/// 按 start 升序，同 start 内先 vendor 后 model。
#[test]
fn token_buckets_are_ordered_by_start_then_vendor_then_model() {
    let (_root, path) = temp();
    store_contract::token_buckets_are_ordered_by_start_then_vendor_then_model(&store_at(&path));
}

/// 本地时间的事件落进同一个 UTC 桶。
#[test]
fn events_written_in_another_time_zone_land_in_the_same_utc_bucket() {
    let (_root, path) = temp();
    store_contract::events_written_in_another_time_zone_land_in_the_same_utc_bucket(&store_at(
        &path,
    ));
}

/// 本地时间的事件写盘再读回来，还是同一个 UTC 桶。
#[test]
fn events_from_another_time_zone_survive_a_round_trip_as_the_same_bucket() {
    let (_root, path) = temp();
    let east8 = FixedOffset::east_opt(8 * 3600).unwrap();
    let elsewhere = at(10, 2).with_timezone(&east8).with_timezone(&Utc);
    {
        let store = store_at(&path);
        store.record_usage(&[
            event("/a.jsonl", "k1", at(10, 1)).input(1).build(),
            event("/a.jsonl", "k2", elsewhere).input(2).build(),
        ]);
    }

    let reopened = store_at(&path);

    let buckets = reopened.token_buckets(at(10, 0));
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].start, at(10, 0));
    assert_eq!(buckets[0].total(), 3);
    // 时间列是微秒 epoch 整数，往返之后是同一个瞬间。
    assert_eq!(
        reopened
            .usage_events()
            .iter()
            .map(|e| e.at)
            .collect::<BTreeSet<_>>(),
        [at(10, 1), at(10, 2)].into_iter().collect()
    );
}

// ========================================================= 跨进程往返

/// 五张表写盘后由新的 `SqliteStore` 原样读回。
#[test]
fn all_five_tables_survive_a_round_trip_through_disk() {
    let (_root, path) = temp();
    let report = UsageReport {
        usage: vec![TokenBucket {
            input: 10,
            ..TokenBucket::empty(at(10, 0), "claude", "opus")
        }],
        notices: [("codex".to_string(), "没登录".to_string())]
            .into_iter()
            .collect(),
        ..UsageReport::empty(at(10, 30))
    };
    let events = [
        event("/a.jsonl", "m:1", at(10, 1))
            .session("sess-1")
            .input(10)
            .output(5)
            .cache_read(3)
            .cache_write(1)
            .build(),
        event("/a.jsonl", "m:2", at(10, 20))
            .vendor("codex")
            .model("gpt")
            .input(4)
            .build(),
    ];
    let before;
    {
        let store = store_at(&path);
        store.save_offset("/a.jsonl", ReadOffset::with_stat(100, 180, at(9, 30)));
        store.save_offset("/b.jsonl", ReadOffset::new(7));
        store.append_quota_samples(&[
            QuotaSample::new("five_hour@acct", "claude", 42.5, at(9, 0), Some(at(14, 0))),
            QuotaSample::new("seven_day", "codex", 90.0, at(9, 30), None),
        ]);
        store.mark_announced("claude:five_hour:low");
        store.mark_announced("codex:seven_day:exhausted");
        store.retain(&report);
        store.record_usage(&events);
        before = snapshot_of(&store);
    }

    let reopened = store_at(&path);

    // 偏移：size 与 modified 也要回来，配方靠它们判断文件有没有被重写。
    assert_eq!(
        reopened.offset("/a.jsonl"),
        Some(ReadOffset::with_stat(100, 180, at(9, 30)))
    );
    assert_eq!(reopened.offset("/b.jsonl"), Some(ReadOffset::new(7)));
    assert_eq!(reopened.offset("/never.jsonl"), None);

    // 采样。
    assert_eq!(
        reopened.samples("five_hour@acct", epoch()),
        vec![QuotaSample::new(
            "five_hour@acct",
            "claude",
            42.5,
            at(9, 0),
            Some(at(14, 0))
        )]
    );
    assert_eq!(
        reopened.samples("seven_day", epoch())[0].remaining_pct,
        90.0
    );

    // 已宣布集合。
    assert_eq!(
        reopened.announced(),
        announced_set(&["claude:five_hour:low", "codex:seven_day:exhausted"])
    );

    // 上次报告。
    assert_eq!(reopened.retained_report(), Some(report));

    // 账本：事件（连同会话 id）与桶都在，且桶仍等于其事件之和。
    assert_eq!(
        reopened.usage_events().into_iter().collect::<HashSet<_>>(),
        events.into_iter().collect::<HashSet<_>>()
    );
    assert_eq!(snapshot_of(&reopened), before);
    assert_eq!(
        snapshot_of(&reopened),
        sum_of_events(&reopened.usage_events())
    );
}

/// 读回来之后继续记账，增量接着原来的桶算。
#[test]
fn recording_after_a_reload_keeps_moving_the_same_bucket_by_deltas() {
    let (_root, path) = temp();
    {
        let store = store_at(&path);
        store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    }

    let reopened = store_at(&path);
    // 同一条响应重读时带上了更完整的 usage：跨进程也只进差值。
    reopened.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(4)
        .build()]);

    let buckets = reopened.token_buckets(at(10, 0));
    assert_eq!(buckets.len(), 1);
    assert_eq!((buckets[0].input, buckets[0].output), (10, 4));
    assert_eq!(
        snapshot_of(&reopened),
        sum_of_events(&reopened.usage_events())
    );
}

/// 存档目录不存在时自己建出来。
#[test]
fn the_target_directory_is_created_when_missing() {
    let (root, _) = temp();
    let nested = root.path().join("a").join("b").join("store.sqlite");
    {
        let store = store_at(&nested);
        store.mark_announced("k");
    }

    assert!(nested.exists());
    let reopened = store_at(&nested);
    assert_eq!(reopened.announced(), announced_set(&["k"]));
}

/// SQL 失败按 `Store` 端口契约 panic：吞掉的话调度器会接着 `save_offset`，
/// 那批用量事件就永久丢了。
#[test]
#[should_panic(expected = "record_usage 失败")]
fn a_missing_table_makes_record_usage_panic() {
    let (_root, path) = temp();
    let store = store_at(&path);
    {
        let conn = rusqlite::Connection::open(&path).expect("打得开裸连接");
        conn.execute("DROP TABLE usage_event", [])
            .expect("删得掉表");
    }

    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
}

/// 历史桶读取失败同样 panic，不许返回空集合：空集合会让采集主循环发出用量为零的报告并覆盖留档，
/// 桌面历史命令也分不出「没有用量」与「读不出来」。
#[test]
#[should_panic(expected = "token_buckets 失败")]
fn a_missing_table_makes_token_buckets_panic() {
    let (_root, path) = temp();
    let store = store_at(&path);
    {
        let conn = rusqlite::Connection::open(&path).expect("打得开裸连接");
        conn.execute("DROP TABLE usage_bucket", [])
            .expect("删得掉表");
    }

    store.token_buckets(epoch());
}

/// 存档里有整份账本，同机其他用户不该读得到：每次打开都把权限收到 0600。
#[cfg(unix)]
#[test]
fn opening_restricts_the_archive_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let mode_of =
        |path: &Path| fs::metadata(path).expect("文件应该在").permissions().mode() & 0o777;
    let loosen = |path: &Path| {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).expect("改得动权限");
    };

    let (root, path) = temp();
    drop(store_at(&path));
    assert_eq!(mode_of(&path), 0o600, "新建的存档只许属主读写");

    // 老版本按默认权限建下的存档，打开一次就该修好。
    loosen(&path);
    drop(store_at(&path));
    assert_eq!(mode_of(&path), 0o600, "每次打开都收紧");

    // 已有的空文件走的是「文件已在」那条路，同样要收紧。
    let empty = root.path().join("empty.sqlite");
    fs::write(&empty, "").expect("写得进临时目录");
    loosen(&empty);
    drop(store_at(&empty));
    assert_eq!(mode_of(&empty), 0o600, "已有空文件也要收紧");
}

/// 两个句柄跨线程往同一个文件写同一条事件：不许 panic，不变量照样成立。
///
/// 两条线（活动线、额度线）共用一个句柄，但守护进程重启交叠、或者桌面壳将来自己
/// 开一个只读句柄时，同一个文件上就会有两个连接——`IMMEDIATE` 事务加
/// `busy_timeout` 兜的就是这种互等。
#[test]
fn two_handles_writing_the_same_event_concurrently_keep_the_invariant() {
    let (_root, path) = temp();
    let first = store_at(&path);
    let second = store_at(&path);
    let shared = event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(5)
        .build();

    std::thread::scope(|scope| {
        for store in [&first, &second] {
            let shared = shared.clone();
            scope.spawn(move || {
                for round in 0..50 {
                    store.record_usage(std::slice::from_ref(&shared));
                    store.record_usage(&[event("/b.jsonl", "m:2", at(10, 20))
                        .input(round % 7 + 1)
                        .build()]);
                }
            });
        }
    });

    assert_eq!(first.last_error(), None, "并发写不该失败");
    assert_eq!(second.last_error(), None, "并发写不该失败");
    assert_eq!(snapshot_of(&first), sum_of_events(&first.usage_events()));
    assert_eq!(snapshot_of(&second), snapshot_of(&first));
}

// ========================================================== 存档损坏

/// 文件不存在：空 Store，不算坏。
#[test]
fn a_missing_file_yields_an_empty_store() {
    let (_root, path) = temp();
    let store = store_at(&path);

    assert_eq!(store.offset("/a.jsonl"), None);
    assert!(store.samples("w", epoch()).is_empty());
    assert!(store.announced().is_empty());
    assert!(store.retained_report().is_none());
    assert!(store.token_buckets(epoch()).is_empty());
    assert_eq!(store.load_warning(), None, "文件不存在不算存档坏掉");
    assert_eq!(store.backup_path(), None);
}

/// 文件里是垃圾字节：改名留档，起空库继续跑。
#[test]
fn a_corrupt_file_is_renamed_aside_and_the_ledger_starts_empty() {
    let (root, path) = temp();
    write_file(&path, "这不是一个 SQLite 数据库");

    let store = store_at(&path);
    store.mark_announced("fresh");

    let backup = store.backup_path().expect("尸体该留下").to_path_buf();
    assert!(
        backup
            .file_name()
            .expect("有文件名")
            .to_string_lossy()
            .starts_with("store.sqlite.corrupt-"),
        "尸体的名字不对：{}",
        backup.display()
    );
    assert_eq!(
        fs::read_to_string(&backup).expect("读得出尸体"),
        "这不是一个 SQLite 数据库",
        "尸体的内容一个字节都不该动"
    );
    assert!(store.load_warning().is_some(), "丢掉存档的理由要留下来");
    assert!(store.token_buckets(epoch()).is_empty());
    // 新库就落在原路径上，下一次打开读得回刚写的东西。
    drop(store);
    assert_eq!(store_at(&path).announced(), announced_set(&["fresh"]));
    assert!(
        dir_entries(root.path())
            .iter()
            .any(|name| name.starts_with("store.sqlite.corrupt-"))
    );
}

/// 同一个时间戳里坏两次不会覆盖上一具尸体。
#[test]
fn a_second_corruption_does_not_overwrite_the_first_corpse() {
    let (_root, path) = temp();
    let mut corpses = Vec::new();
    for round in 0..2 {
        write_file(&path, &format!("坏第 {round} 次"));
        let store = store_at(&path);
        corpses.push(store.backup_path().expect("尸体该留下").to_path_buf());
    }

    assert_ne!(corpses[0], corpses[1]);
    assert_eq!(
        fs::read_to_string(&corpses[0]).expect("读得出"),
        "坏第 0 次"
    );
    assert_eq!(
        fs::read_to_string(&corpses[1]).expect("读得出"),
        "坏第 1 次"
    );
}

/// `OnCorrupt::Fail`：坏存档在构造期就报出来，那时还在 `main` 里。
#[test]
fn on_corrupt_fail_reports_a_broken_archive_at_construction_time() {
    let (_root, path) = temp();
    write_file(&path, "这不是一个 SQLite 数据库");

    let error = SqliteStore::open(options(&path).on_corrupt(OnCorrupt::Fail))
        .err()
        .expect("坏存档要报错");

    assert!(matches!(error, StoreError::Corrupt { .. }), "{error}");
    assert!(path.exists(), "报错的那条路不该动文件");
}

/// `OnCorrupt::Fail` 只管「坏」，不管「没有」：文件不存在仍然是一个空 Store。
#[test]
fn on_corrupt_fail_still_accepts_a_missing_file() {
    let (_root, path) = temp();

    let store =
        SqliteStore::open(options(&path).on_corrupt(OnCorrupt::Fail)).expect("文件不存在不算坏");

    assert!(store.announced().is_empty());
}

/// `user_version` 比本版本新：不看 `on_corrupt` 是 `Discard` 还是 `Fail`，
/// 一律直接报错，文件原地不动——不改名、不新建尸体、也不起空库。
#[test]
fn a_newer_schema_version_is_rejected_regardless_of_on_corrupt() {
    for on_corrupt in [OnCorrupt::Discard, OnCorrupt::Fail] {
        let (root, path) = temp();
        {
            let store = store_at(&path);
            store.mark_announced("won't matter");
        }
        let newer = SqliteStore::SCHEMA_VERSION + 1;
        {
            let conn = rusqlite::Connection::open(&path).expect("打得开裸连接");
            conn.pragma_update(None, "user_version", newer)
                .expect("改得动版本号");
        }

        let error = SqliteStore::open(options(&path).on_corrupt(on_corrupt))
            .err()
            .expect("更新的 user_version 要直接报错");
        assert!(
            matches!(
                error,
                StoreError::TooNew {
                    found,
                    supported: SqliteStore::SCHEMA_VERSION,
                    ..
                } if found == newer
            ),
            "{error}"
        );

        // 报错的那条路不该动文件：不改名、不新建尸体，版本号还是我们改过的那个。
        assert!(
            !dir_entries(root.path())
                .iter()
                .any(|name| name.contains(".corrupt-") || name.contains(".imported-")),
            "TooNew 不该产生任何尸体或导入文件：{:?}",
            dir_entries(root.path())
        );
        let conn = rusqlite::Connection::open(&path).expect("文件还在，打得开");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("读得出版本号");
        assert_eq!(version, newer, "报错的那条路不该动文件");
    }
}

// ============================================================ 从 v1 到 v2

/// v1 存档的建表语句：`usage_event` 主键 `(source, key)`，没有 `usage_event_source`。
/// 照抄 v1 的 `SCHEMA`，迁移用例拿它手工造旧存档。
const V1_SCHEMA: &str = r"
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE source_offset (path TEXT PRIMARY KEY, bytes INTEGER NOT NULL, size INTEGER, modified_us INTEGER);
CREATE TABLE usage_event (
    source TEXT NOT NULL, key TEXT NOT NULL, session_id TEXT, at_us INTEGER NOT NULL,
    vendor TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL,
    PRIMARY KEY (source, key)
);
CREATE INDEX usage_event_by_session ON usage_event (session_id, at_us);
CREATE INDEX usage_event_by_at      ON usage_event (at_us);
CREATE TABLE usage_bucket (
    start_us INTEGER NOT NULL, vendor TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL,
    PRIMARY KEY (start_us, vendor, model)
);
CREATE TABLE quota_sample (
    window_id TEXT NOT NULL, vendor TEXT NOT NULL, observed_at_us INTEGER NOT NULL,
    remaining_pct REAL NOT NULL, reset_at_us INTEGER,
    PRIMARY KEY (window_id, observed_at_us)
);
CREATE TABLE announced (key TEXT PRIMARY KEY);
CREATE TABLE retained_report (id INTEGER PRIMARY KEY, generated_at_us INTEGER NOT NULL, body TEXT NOT NULL);
INSERT INTO meta (key, value) VALUES ('schema_version', '1');
PRAGMA user_version = 1;
";

/// 造一份 v1 存档：事件按给定顺序插入（rowid 即顺序），桶照 v1 的规则按**每一行**加
/// ——跨文件的复制品在 v1 里各算一遍，这正是 v2 要纠正的。
fn write_v1_archive(path: &Path, rows: &[UsageEvent]) {
    let conn = rusqlite::Connection::open(path).expect("建得出 v1 存档");
    conn.execute_batch(V1_SCHEMA).expect("v1 建表");
    for e in rows {
        conn.execute(
            "INSERT INTO usage_event (source, key, session_id, at_us, vendor, model,
                                      input, output, cache_read, cache_write)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            rusqlite::params![
                e.source,
                e.key,
                e.session_id,
                e.at.timestamp_micros(),
                e.vendor,
                e.model,
                e.input as i64,
                e.output as i64,
                e.cache_read as i64,
                e.cache_write as i64,
            ],
        )
        .expect("写得进 v1 事件");
    }
    let mut buckets: BTreeMap<(i64, &str, &str), [i64; 4]> = BTreeMap::new();
    for e in rows {
        let start = TokenBucket::period_start(e.at).timestamp_micros();
        let sums = buckets
            .entry((start, e.vendor.as_str(), e.model.as_str()))
            .or_default();
        sums[0] += e.input as i64;
        sums[1] += e.output as i64;
        sums[2] += e.cache_read as i64;
        sums[3] += e.cache_write as i64;
    }
    for ((start, vendor, model), sums) in buckets {
        conn.execute(
            "INSERT INTO usage_bucket (start_us, vendor, model, input, output, cache_read, cache_write)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![start, vendor, model, sums[0], sums[1], sums[2], sums[3]],
        )
        .expect("写得进 v1 桶");
    }
}

/// 裸连接读一个整数。
fn query_int(path: &Path, sql: &str) -> i64 {
    rusqlite::Connection::open(path)
        .expect("打得开裸连接")
        .query_row(sql, [], |row| row.get(0))
        .expect("查得出来")
}

/// 探针：v1 存档里有跨文件的复制品、两个文件撞上的旧 `c:` / `n:` 键。打开即迁移：
/// 事件按 `(vendor, key)` 去重、来源集合一行不少、旧键带上路径、桶按去重后的事件重算、
/// 版本号经 v2 到 3、修订号动过一次。
#[test]
fn a_v1_archive_is_migrated_to_content_addressed_events_on_open() {
    let (_root, path) = temp();
    let rows = vec![
        // 同一次响应被抄进三个文件：v1 记了三遍。
        event("/a.jsonl", "m:1", at(10, 1))
            .session("sess-1")
            .input(10)
            .output(5)
            .build(),
        event("/b.jsonl", "m:1", at(10, 1))
            .session("sess-1")
            .input(10)
            .output(5)
            .build(),
        event("/c.jsonl", "m:1", at(10, 1))
            .session("sess-1")
            .input(10)
            .output(5)
            .build(),
        event("/a.jsonl", "r:req-2", at(10, 20)).input(3).build(),
        event("/b.jsonl", "r:req-2", at(10, 20)).input(3).build(),
        // 旧的文件局部键：两个文件撞上同一个 `c:4` / `n:4096`，是两次不同的响应。
        event("/x.jsonl", "c:4", at(10, 5))
            .vendor("codex")
            .model("gpt")
            .input(7)
            .build(),
        event("/y.jsonl", "c:4", at(10, 5))
            .vendor("codex")
            .model("gpt")
            .input(11)
            .build(),
        event("/x.jsonl", "n:4096", at(10, 6))
            .vendor("codex")
            .model("gpt")
            .input(2)
            .build(),
        event("/z.jsonl", "n:4096", at(10, 6)).input(1).build(),
    ];
    write_v1_archive(&path, &rows);
    let v1_total = query_int(
        &path,
        "SELECT sum(input + output + cache_read + cache_write) FROM usage_bucket",
    );
    assert_eq!(v1_total, 72, "v1 把复制品各算一遍：45 + 6 + 7 + 11 + 2 + 1");
    // 两家各一个已追踪文件，读到一半。
    {
        let conn = rusqlite::Connection::open(&path).expect("打得开裸连接");
        for tracked in ["/a.jsonl", "/x.jsonl"] {
            conn.execute(
                "INSERT INTO source_offset (path, bytes, size, modified_us) VALUES (?1, 500, 800, ?2)",
                rusqlite::params![tracked, at(9, 30).timestamp_micros()],
            )
            .expect("写得进 v1 偏移");
        }
    }

    let store = store_at(&path);

    // 已读字节清零、size 与 mtime 原样：v2 首轮把已追踪文件从 0 重读，补回少记的响应。
    for tracked in ["/a.jsonl", "/x.jsonl"] {
        assert_eq!(
            store.offset(tracked),
            Some(ReadOffset::with_stat(0, 800, at(9, 30))),
            "{tracked}"
        );
    }

    // 版本号：v1 先到 v2，再一路到 v3。
    assert_eq!(SqliteStore::SCHEMA_VERSION, 3);
    assert_eq!(query_int(&path, "PRAGMA user_version"), 3);
    assert_eq!(
        query_int(
            &path,
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'"
        ),
        3
    );

    // 事件：按 (vendor, key) 去重，旧的文件局部键带上路径、互不相撞。
    let events = store.usage_events();
    assert_eq!(
        events
            .iter()
            .map(|e| (e.vendor.as_str(), e.key.as_str(), e.source.as_str()))
            .collect::<BTreeSet<_>>(),
        [
            ("claude", "m:1", "/a.jsonl"),
            ("claude", "r:req-2", "/a.jsonl"),
            ("codex", "c:/x.jsonl:4", "/x.jsonl"),
            ("codex", "c:/y.jsonl:4", "/y.jsonl"),
            ("codex", "n:/x.jsonl:4096", "/x.jsonl"),
            ("claude", "n:/z.jsonl:4096", "/z.jsonl"),
        ]
        .into_iter()
        .collect(),
        "复制品只留 rowid 最小那行（source 是首次读到的文件）"
    );
    assert_eq!(
        events
            .iter()
            .find(|e| e.key == "m:1")
            .and_then(|e| e.session_id.clone()),
        Some("sess-1".to_string()),
        "会话 id 随事件搬过来"
    );

    // 来源集合：v1 的每一行都是一条 (vendor, key, source)。
    assert_eq!(
        query_int(&path, "SELECT count(*) FROM usage_event_source"),
        rows.len() as i64
    );

    // 桶：恰等于去重后的事件之和。
    assert_eq!(snapshot_of(&store), sum_of_events(&events));
    assert_eq!(total_of(&store), 39, "15 + 3 + 7 + 11 + 2 + 1");

    // 迁移改了账本：修订号的计数段动过一次（再开一次没有迁移，从 0 起）。
    assert_eq!(counter_part(&store.usage_revision()), 1);

    // 来源集合真的被搬过来了：撤回 /a 之后 m:1、r:req-2 还被别的文件持有。
    store.forget_source("/a.jsonl");
    assert_eq!(store.usage_events().len(), 6);
    assert_eq!(total_of(&store), 39);
    store.save_offset("/x.jsonl", ReadOffset::with_stat(800, 800, at(9, 30)));
    drop(store);

    let reopened = store_at(&path);
    assert_eq!(counter_part(&reopened.usage_revision()), 0, "只迁移一次");
    assert_eq!(
        reopened.offset("/x.jsonl"),
        Some(ReadOffset::with_stat(800, 800, at(9, 30))),
        "只在迁移那一次清零，之后的打开不动偏移"
    );
    assert_eq!(reopened.usage_events().len(), 6);
    assert_eq!(
        query_int(&path, "SELECT count(*) FROM usage_event_source"),
        rows.len() as i64 - 2,
        "/a 的两条来源已撤回"
    );
}

/// 探针：迁移事务失败不是损坏。`user_version = 1` 但 `usage_event` 缺 `session_id` 列，
/// 迁移读 v1 行时失败：`open` 返回 `MigrationFailed`，不看 `on_corrupt`、不改名、不起空库，
/// 原文件的大小与修改时间都不变，仍是完整的 v1，下次启动再试。
#[test]
fn a_failed_v1_migration_is_reported_and_leaves_the_file_alone() {
    for on_corrupt in [OnCorrupt::Discard, OnCorrupt::Fail] {
        let (root, path) = temp();
        {
            let conn = rusqlite::Connection::open(&path).expect("建得出 v1 存档");
            // v1 存档由 SqliteStore 建，恒为 WAL；照样建，打开时切日志模式才不改写文件头。
            let _: String = conn
                .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
                .expect("切得到 WAL");
            let schema = V1_SCHEMA.replace("session_id TEXT, ", "").replace(
                "CREATE INDEX usage_event_by_session ON usage_event (session_id, at_us);\n",
                "",
            );
            conn.execute_batch(&schema).expect("建得出缺列的 v1 表");
            conn.execute(
                "INSERT INTO usage_event (source, key, at_us, vendor, model,
                                          input, output, cache_read, cache_write)
                 VALUES ('/a.jsonl', 'm:1', 0, 'claude', 'opus', 1, 0, 0, 0)",
                [],
            )
            .expect("写得进 v1 事件");
        }
        let before = fs::metadata(&path).expect("有文件");
        let before = (before.len(), before.modified().expect("有修改时间"));

        let error = SqliteStore::open(options(&path).on_corrupt(on_corrupt))
            .err()
            .expect("迁移失败要报错，不能起空库");

        assert!(
            matches!(error, StoreError::MigrationFailed { .. }),
            "{error}"
        );
        let after = fs::metadata(&path).expect("原文件还在原路径");
        assert_eq!(
            (after.len(), after.modified().expect("有修改时间")),
            before,
            "原文件不动"
        );
        assert!(
            !dir_entries(root.path())
                .iter()
                .any(|name| name.contains(".corrupt-")),
            "迁移失败不改名隔离：{:?}",
            dir_entries(root.path())
        );
        assert_eq!(query_int(&path, "PRAGMA user_version"), 1, "仍是完整的 v1");
    }
}

/// 探针：v1 里同一次响应的三行复制品数值不同（总和 10、30、20）。迁移按 `record_usage` 的
/// 合并规则留总和最大的那份，与 rowid 顺序无关；`source` 仍是 rowid 最小那行的文件。
#[test]
fn migrating_v1_keeps_the_copy_with_the_largest_total() {
    let (_root, path) = temp();
    let rows = vec![
        event("/a.jsonl", "m:9", at(10, 1)).input(10).build(),
        event("/b.jsonl", "m:9", at(10, 20))
            .model("sonnet")
            .input(10)
            .output(20)
            .build(),
        event("/c.jsonl", "m:9", at(10, 40))
            .input(10)
            .output(10)
            .build(),
    ];
    write_v1_archive(&path, &rows);

    let store = store_at(&path);

    let events = store.usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (
            events[0].at,
            events[0].model.as_str(),
            events[0].input + events[0].output
        ),
        (at(10, 20), "sonnet", 30),
        "留总和最大的那份"
    );
    assert_eq!(events[0].source, "/a.jsonl");
    assert_eq!(snapshot_of(&store), sum_of_events(&events));
    assert_eq!(total_of(&store), 30);
    assert_eq!(
        query_int(&path, "SELECT count(*) FROM usage_event_source"),
        3
    );
}

// ======================================================== 从 store.json 导入

/// 一份真实落下来的 `store.json`，七个键齐全。
///
/// **换成 SQLite 之后仍然必须读得回它**，所以导入要吃得下它的一切：
/// `ReadOffset` 的 `size` / `modified` 缺键、`QuotaSample` 的 `resetAt` 显式 `null`、
/// 报告里的 `notices` 与 `usage`、事件与桶的九个键。
const DART_STORE_JSON: &str = r#"{"schemaVersion":1,"offsets":{"/a.jsonl":{"bytes":100,"size":180,"modified":"2026-09-18T09:30:00.000Z"},"/b.jsonl":{"bytes":7}},"samples":[{"windowId":"five_hour@acct","vendor":"claude","remainingPct":42.5,"observedAt":"2026-09-18T09:00:00.000Z","resetAt":"2026-09-18T14:00:00.000Z"},{"windowId":"seven_day","vendor":"codex","remainingPct":90.0,"observedAt":"2026-09-18T09:30:00.000Z","resetAt":null}],"announced":["claude:five_hour:low","codex:seven_day:exhausted"],"report":{"schemaVersion":1,"generatedAt":"2026-09-18T10:30:00.000Z","accounts":[],"quotas":[],"sessions":[],"turns":[],"usage":[{"start":"2026-09-18T10:00:00.000Z","vendor":"claude","model":"opus","input":10,"output":0,"cacheRead":0,"cacheWrite":0}],"notices":{"codex":"没登录"}},"events":[{"source":"/a.jsonl","key":"m:1","at":"2026-09-18T10:01:00.000Z","vendor":"claude","model":"opus","input":10,"output":5,"cacheRead":3,"cacheWrite":1},{"source":"/a.jsonl","key":"m:2","at":"2026-09-18T10:20:00.000Z","vendor":"codex","model":"gpt","input":4,"output":0,"cacheRead":0,"cacheWrite":0}],"buckets":[{"start":"2026-09-18T10:00:00.000Z","vendor":"claude","model":"opus","input":10,"output":5,"cacheRead":3,"cacheWrite":1},{"start":"2026-09-18T10:15:00.000Z","vendor":"codex","model":"gpt","input":4,"output":0,"cacheRead":0,"cacheWrite":0}]}"#;

/// 在 `store.sqlite` 的同目录放一份旧存档。
fn write_legacy_json(path: &Path, contents: &str) -> PathBuf {
    let json = path.with_file_name("store.json");
    write_file(&json, contents);
    json
}

/// 六张表一条不漏地导进来，JSON 被改名留档。
#[test]
fn an_existing_store_json_is_imported_table_by_table() {
    let (root, path) = temp();
    write_legacy_json(&path, DART_STORE_JSON);

    let store = store_at(&path);

    // 一、偏移两条，老格式只有 bytes 的那条也回来了。
    assert_eq!(
        store.offset("/a.jsonl"),
        Some(ReadOffset::with_stat(100, 180, at(9, 30)))
    );
    assert_eq!(store.offset("/b.jsonl"), Some(ReadOffset::new(7)));

    // 二、采样两条，逐字段与 JSON 相等（`resetAt` 为空的那条仍然是空）。
    assert_eq!(
        store.samples("five_hour@acct", epoch()),
        vec![QuotaSample::new(
            "five_hour@acct",
            "claude",
            42.5,
            at(9, 0),
            Some(at(14, 0))
        )]
    );
    assert_eq!(
        store.samples("seven_day", epoch()),
        vec![QuotaSample::new(
            "seven_day",
            "codex",
            90.0,
            at(9, 30),
            None
        )]
    );

    // 三、已宣布两条。
    assert_eq!(
        store.announced(),
        announced_set(&["claude:five_hour:low", "codex:seven_day:exhausted"])
    );

    // 四、报告一份。
    let report = store.retained_report().expect("报告导得进来");
    assert_eq!(report.generated_at, at(10, 30));
    assert_eq!(
        report.notices.get("codex").map(String::as_str),
        Some("没登录")
    );
    assert_eq!(report.usage.len(), 1);

    // 五、事件两条，会话 id 一律为空（旧格式没记）。
    let events = store.usage_events();
    assert_eq!(events.len(), 2);
    assert!(
        events.iter().all(|e| e.session_id.is_none()),
        "旧 JSON 没有会话 id，导进来的行必须是空"
    );

    // 六、桶两条，与 JSON 里那两条逐字段相等。
    assert_eq!(
        store.token_buckets(epoch()),
        vec![
            TokenBucket {
                input: 10,
                output: 5,
                cache_read: 3,
                cache_write: 1,
                ..TokenBucket::empty(at(10, 0), "claude", "opus")
            },
            TokenBucket {
                input: 4,
                ..TokenBucket::empty(at(10, 15), "codex", "gpt")
            },
        ]
    );
    assert_eq!(snapshot_of(&store), sum_of_events(&store.usage_events()));
    // 桶与事件本来就自洽，不该有「已重算」那句话。
    assert_eq!(store.load_warning(), None);

    // 七、JSON 被改名留档，原名不在了。
    let names = json_entries(root.path());
    assert_eq!(names.len(), 1, "JSON 应当只剩改名后的那一份：{names:?}");
    assert!(
        names[0].starts_with("store.json.imported-"),
        "改名后的名字不对：{names:?}"
    );
    assert_eq!(
        store.imported_from().map(Path::to_path_buf),
        Some(root.path().join(&names[0]))
    );
}

/// 再打开一次不会重新导入，也不会再改一次名。
#[test]
fn opening_twice_imports_only_once() {
    let (root, path) = temp();
    write_legacy_json(&path, DART_STORE_JSON);

    let first_names = {
        let store = store_at(&path);
        store.mark_announced("after-import");
        json_entries(root.path())
    };

    let reopened = store_at(&path);

    assert_eq!(json_entries(root.path()), first_names, "不该再改一次名");
    assert_eq!(reopened.load_warning(), None);
    assert_eq!(reopened.imported_from(), None, "这一次没有旧文件要留档");
    assert_eq!(reopened.usage_events().len(), 2, "事件不该被导第二遍");
    assert!(
        reopened.announced().contains("after-import"),
        "导入之后写进去的东西还在"
    );
}

/// 一次性导入旧 `store.json` 成功也算一次提交：修订号从 1 起，不是 0；
/// 再打开一次（这次没有旧文件可导）不会再往前走。
#[test]
fn importing_a_legacy_json_bumps_the_revision_once() {
    let (_root, path) = temp();
    write_legacy_json(&path, DART_STORE_JSON);

    let store = store_at(&path);
    assert_eq!(
        counter_part(&store.usage_revision()),
        1,
        "导入成功即一次提交"
    );
    drop(store);

    let reopened = store_at(&path);
    assert_eq!(
        counter_part(&reopened.usage_revision()),
        0,
        "这次没有旧文件，从 0 开始"
    );
}

/// sqlite 已经在时只认 sqlite：同目录的 JSON 不读也不改名。
#[test]
fn an_existing_sqlite_wins_and_the_json_is_left_alone() {
    let (root, path) = temp();
    {
        let store = store_at(&path);
        store.mark_announced("from-sqlite");
    }
    write_legacy_json(&path, DART_STORE_JSON);

    let store = store_at(&path);

    assert_eq!(store.announced(), announced_set(&["from-sqlite"]));
    assert!(store.usage_events().is_empty(), "JSON 不该被读");
    assert_eq!(json_entries(root.path()), vec!["store.json".to_string()]);
    assert_eq!(
        fs::read_to_string(path.with_file_name("store.json")).unwrap(),
        DART_STORE_JSON
    );
}

/// 坏 JSON 一律不导入：起空库、留下理由、JSON 原地不动。
///
/// 五种坏法各来一次，容错语义与旧 JSON 存档的加载路径一字不差。
#[test]
fn a_broken_json_is_not_imported_and_is_left_in_place() {
    let broken = [
        // 畸形 JSON。
        "{\"announced\": [\"a\", ".to_string(),
        // 根不是对象。
        "[1, 2, 3]".to_string(),
        // 某张表类型不对：其余四张是好的也不留半份。
        json!({
            "schemaVersion": 1,
            "offsets": {"/a.jsonl": {"bytes": 10}},
            "samples": {"oops": 1},
            "announced": ["k"],
            "report": UsageReport::empty(at(10, 0)),
            "events": [],
            "buckets": [],
        })
        .to_string(),
        // announced 里混进非字符串。
        json!({"announced": ["a", 7]}).to_string(),
        // 事件缺字段。
        json!({"events": [{"source": "/a.jsonl", "key": "k"}]}).to_string(),
    ];

    for contents in broken {
        let (root, path) = temp();
        let json = write_legacy_json(&path, &contents);

        let error = SqliteStore::open(options(&path))
            .err()
            .expect("导入失败须阻止空库发布");
        assert!(matches!(error, StoreError::MigrationFailed { .. }));
        assert!(!path.exists(), "失败不能留下屏蔽下次导入的正式库");
        assert_eq!(json_entries(root.path()), vec!["store.json".to_string()]);
        assert_eq!(fs::read_to_string(&json).expect("读得出"), contents);

        // 修复来源后直接重开，不手动移走 SQLite；自然重试并保留旧历史。
        fs::write(&json, r#"{"announced":["recovered-history"]}"#).unwrap();
        let store = store_at(&path);
        assert!(store.announced().contains("recovered-history"));
        assert!(store.imported_from().is_some());
    }
}

/// 缺表的老文件：有什么导什么，不算坏。
#[test]
fn an_old_json_missing_tables_imports_what_is_there() {
    let (_root, path) = temp();
    write_legacy_json(&path, &json!({"announced": ["k"]}).to_string());

    let store = store_at(&path);

    assert_eq!(store.announced(), announced_set(&["k"]));
    assert!(store.token_buckets(epoch()).is_empty());
    assert!(store.retained_report().is_none());
    assert_eq!(store.load_warning(), None, "缺键不算坏");
    assert!(store.imported_from().is_some(), "导成了就该改名留档");
}

/// 桶的 start 没对齐：导入后按对齐的键落桶。
#[test]
fn an_unaligned_bucket_start_is_realigned_on_import() {
    let (_root, path) = temp();
    // 手改过（或被外部程序写坏）的文件才会这样：10:07 不是 15 分钟边界。
    write_legacy_json(
        &path,
        &json!({
            "buckets": [TokenBucket { input: 5, ..TokenBucket::empty(at(10, 7), "claude", "opus") }],
            "events": [{
                "source": "/a.jsonl", "key": "k", "at": "2026-09-18T10:07:00.000Z",
                "vendor": "claude", "model": "opus",
                "input": 5, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            }],
        })
        .to_string(),
    );

    let store = store_at(&path);

    let buckets = store.token_buckets(epoch());
    assert_eq!(buckets.len(), 1);
    assert_eq!(
        buckets[0].start,
        at(10, 0),
        "协议规定 start 已对齐到 15 分钟边界"
    );
    assert_eq!(buckets[0].input, 5, "对齐不该丢计数");
    // 按对齐后的 start 过滤才是一致的口径。
    assert!(store.token_buckets(at(10, 15)).is_empty());
    assert_eq!(store.load_warning(), None, "对齐之后两边就一致了");
}

/// 两条桶落在同一个对齐键上：合并而不是相互覆盖。
#[test]
fn two_buckets_on_the_same_aligned_key_are_merged_on_import() {
    let (_root, path) = temp();
    write_legacy_json(
        &path,
        &json!({
            "buckets": [
                TokenBucket { input: 5, ..TokenBucket::empty(at(10, 0), "claude", "opus") },
                TokenBucket { input: 9, output: 2, ..TokenBucket::empty(at(10, 7), "claude", "opus") },
            ],
            "events": [
                {"source": "/a.jsonl", "key": "k1", "at": "2026-09-18T10:00:00.000Z",
                 "vendor": "claude", "model": "opus",
                 "input": 5, "output": 0, "cacheRead": 0, "cacheWrite": 0},
                {"source": "/a.jsonl", "key": "k2", "at": "2026-09-18T10:07:00.000Z",
                 "vendor": "claude", "model": "opus",
                 "input": 9, "output": 2, "cacheRead": 0, "cacheWrite": 0},
            ],
        })
        .to_string(),
    );

    let store = store_at(&path);

    let buckets = store.token_buckets(epoch());
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].start, at(10, 0));
    assert_eq!(buckets[0].input, 14, "5 + 9，一个 token 都不该被静默吞掉");
    assert_eq!(buckets[0].output, 2);
    assert_eq!(store.load_warning(), None);
}

/// **旧存档里桶比事件少**：导入后桶等于事件之和，不 panic，也不算导入失败。
///
/// 桶的减法只能用 `saturating_sub`：换成 `expect` 的话，「存档里桶少于事件」
/// 在下一次撤回时就会让守护进程启动即崩。
#[test]
fn an_archive_whose_buckets_are_short_is_recomputed_from_its_events() {
    let (_root, path) = temp();
    write_legacy_json(
        &path,
        &json!({
            "events": [
                {"source": "/a.jsonl", "key": "k1", "at": "2026-09-18T10:01:00.000Z",
                 "vendor": "claude", "model": "opus",
                 "input": 10, "output": 5, "cacheRead": 0, "cacheWrite": 0},
                {"source": "/a.jsonl", "key": "k2", "at": "2026-09-18T10:02:00.000Z",
                 "vendor": "claude", "model": "opus",
                 "input": 3, "output": 0, "cacheRead": 0, "cacheWrite": 0},
            ],
            // 桶表整个空着：与事件对不上。
            "buckets": [],
        })
        .to_string(),
    );

    let store = store_at(&path);

    assert_eq!(snapshot_of(&store), sum_of_events(&store.usage_events()));
    assert_eq!(total_of(&store), 18);
    assert!(
        store
            .load_warning()
            .is_some_and(|warning| warning.contains("按事件重算")),
        "桶与事件对不上要记一句：{:?}",
        store.load_warning()
    );
    assert!(
        store.imported_from().is_some(),
        "对不上也算导入成功，照样改名"
    );

    // 而且撤回不炸：桶被减到 0，账本回到空。
    store.forget_source("/a.jsonl");
    assert!(store.token_buckets(epoch()).is_empty());
}

/// 旧存档里桶比事件多：同样按事件重算，多出来的那份不进账。
#[test]
fn an_archive_whose_buckets_are_long_is_recomputed_from_its_events() {
    let (_root, path) = temp();
    write_legacy_json(
        &path,
        &json!({
            "events": [
                {"source": "/a.jsonl", "key": "k1", "at": "2026-09-18T10:01:00.000Z",
                 "vendor": "claude", "model": "opus",
                 "input": 10, "output": 0, "cacheRead": 0, "cacheWrite": 0},
            ],
            "buckets": [
                TokenBucket { input: 999, ..TokenBucket::empty(at(10, 0), "claude", "opus") },
            ],
        })
        .to_string(),
    );

    let store = store_at(&path);

    assert_eq!(total_of(&store), 10, "桶不信 JSON，只信事件");
    assert_eq!(snapshot_of(&store), sum_of_events(&store.usage_events()));
    assert!(
        store
            .load_warning()
            .is_some_and(|warning| warning.contains("按事件重算"))
    );
}

/// 空的 `store.json`：没什么可导，也不算坏，照样改名留档。
#[test]
fn an_empty_json_imports_nothing_and_is_still_filed_away() {
    let (root, path) = temp();
    write_legacy_json(&path, "   \n\t ");

    let store = store_at(&path);

    assert_eq!(store.load_warning(), None, "空文件不算坏");
    assert!(store.announced().is_empty());
    assert_eq!(json_entries(root.path()).len(), 1);
    assert!(json_entries(root.path())[0].starts_with("store.json.imported-"));
}

/// 导入之后的库照常是一个能记账的库：接着写，重开还在。
#[test]
fn recording_after_an_import_keeps_moving_the_imported_buckets() {
    let (_root, path) = temp();
    write_legacy_json(&path, DART_STORE_JSON);
    {
        let store = store_at(&path);
        // 同一条响应重读时带上了更完整的 usage：跨「JSON → sqlite」也只进差值。
        store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
            .input(10)
            .output(5)
            .cache_read(3)
            .cache_write(9)
            .build()]);
    }

    let reopened = store_at(&path);

    assert_eq!(
        snapshot_of(&reopened),
        sum_of_events(&reopened.usage_events())
    );
    let opus = reopened.token_buckets(at(10, 0));
    assert_eq!(opus[0].cache_write, 9, "1 被 9 取代，不是 1 + 9");
    assert_eq!(
        reopened.usage_events().len(),
        2,
        "覆盖的是同一条，不是新增一条"
    );
}

/// 旧 `store.json` 的导入走 v2 写路径：`c:` / `n:` 键先带上路径，跨文件的复制品只算一次，
/// 来源集合照样记全。
#[test]
fn a_legacy_json_import_rekeys_local_keys_and_counts_copies_once() {
    let (_root, path) = temp();
    let row = |source: &str, key: &str, input: u64| {
        json!({"source": source, "key": key, "at": "2026-09-18T10:01:00.000Z",
               "vendor": "claude", "model": "opus",
               "input": input, "output": 0, "cacheRead": 0, "cacheWrite": 0})
    };
    write_legacy_json(
        &path,
        &json!({"events": [
            row("/a.jsonl", "m:1", 10),
            row("/b.jsonl", "m:1", 10),
            row("/a.jsonl", "c:4", 7),
            row("/b.jsonl", "c:4", 11),
            row("/a.jsonl", "n:4096", 2),
            row("/b.jsonl", "n:4096", 1),
        ]})
        .to_string(),
    );

    let store = store_at(&path);

    assert_eq!(
        store
            .usage_events()
            .iter()
            .map(|e| e.key.clone())
            .collect::<BTreeSet<_>>(),
        [
            "m:1",
            "c:/a.jsonl:4",
            "c:/b.jsonl:4",
            "n:/a.jsonl:4096",
            "n:/b.jsonl:4096",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    );
    assert_eq!(total_of(&store), 31, "m:1 只算一次：10 + 7 + 11 + 2 + 1");
    assert_eq!(snapshot_of(&store), sum_of_events(&store.usage_events()));
    assert_eq!(
        query_int(&path, "SELECT count(*) FROM usage_event_source"),
        6
    );

    store.forget_source("/a.jsonl");
    assert_eq!(total_of(&store), 22, "m:1 还被 /b 持有：10 + 11 + 1");
}

/// 一个字节都没被改过的 JSON，行数与查询结果都与原文一致。
///
/// 与上面那条「逐表导入」互补：这条直接拿 `serde_json` 解出来的原文比，
/// 不依赖手写的期望值。
#[test]
fn imported_rows_match_the_json_text_one_by_one() {
    let (_root, path) = temp();
    write_legacy_json(&path, DART_STORE_JSON);
    let original: Value = serde_json::from_str(DART_STORE_JSON).expect("是 JSON");

    let store = store_at(&path);

    assert_eq!(
        store.usage_events().len(),
        original["events"].as_array().unwrap().len()
    );
    assert_eq!(
        store.token_buckets(epoch()).len(),
        original["buckets"].as_array().unwrap().len()
    );
    for bucket in store.token_buckets(epoch()) {
        let expected = original["buckets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| {
                item["vendor"] == bucket.vendor.as_str() && item["model"] == bucket.model.as_str()
            })
            .expect("JSON 里有这个桶");
        assert_eq!(expected["input"].as_u64().unwrap(), bucket.input);
        assert_eq!(expected["output"].as_u64().unwrap(), bucket.output);
        assert_eq!(expected["cacheRead"].as_u64().unwrap(), bucket.cache_read);
        assert_eq!(expected["cacheWrite"].as_u64().unwrap(), bucket.cache_write);
    }
    for sample in original["samples"].as_array().unwrap() {
        let window = sample["windowId"].as_str().unwrap();
        let stored = store.samples(window, epoch());
        assert_eq!(stored.len(), 1, "{window}");
        assert_eq!(stored[0].vendor, sample["vendor"].as_str().unwrap());
        assert_eq!(
            stored[0].remaining_pct,
            sample["remainingPct"].as_f64().unwrap()
        );
        assert_eq!(
            stored[0].reset_at.is_some(),
            !sample["resetAt"].is_null(),
            "{window} 的 resetAt"
        );
    }
    assert_eq!(
        store.announced(),
        original["announced"]
            .as_array()
            .unwrap()
            .iter()
            .map(|key| key.as_str().unwrap().to_string())
            .collect::<BTreeSet<_>>()
    );
}

// ============================================================ 从 v2 到 v3

/// v2 存档的建表语句：`source_offset` 还没有 `identity` 与 `state` 两列。
/// 照抄 v2 的 `SCHEMA`，迁移用例拿它手工造旧存档。
const V2_SCHEMA: &str = r"
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE source_offset (path TEXT PRIMARY KEY, bytes INTEGER NOT NULL, size INTEGER, modified_us INTEGER);
CREATE TABLE usage_event (
    source TEXT NOT NULL, key TEXT NOT NULL, session_id TEXT, at_us INTEGER NOT NULL,
    vendor TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL,
    PRIMARY KEY (vendor, key)
);
CREATE INDEX usage_event_by_session ON usage_event (session_id, at_us);
CREATE INDEX usage_event_by_at      ON usage_event (at_us);
CREATE TABLE usage_event_source (
    vendor TEXT NOT NULL, key TEXT NOT NULL, source TEXT NOT NULL,
    PRIMARY KEY (vendor, key, source)
);
CREATE INDEX usage_event_source_by_source ON usage_event_source (source);
CREATE TABLE usage_bucket (
    start_us INTEGER NOT NULL, vendor TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL,
    PRIMARY KEY (start_us, vendor, model)
);
CREATE TABLE quota_sample (
    window_id TEXT NOT NULL, vendor TEXT NOT NULL, observed_at_us INTEGER NOT NULL,
    remaining_pct REAL NOT NULL, reset_at_us INTEGER,
    PRIMARY KEY (window_id, observed_at_us)
);
CREATE TABLE announced (key TEXT PRIMARY KEY);
CREATE TABLE retained_report (id INTEGER PRIMARY KEY, generated_at_us INTEGER NOT NULL, body TEXT NOT NULL);
INSERT INTO meta (key, value) VALUES ('schema_version', '2');
PRAGMA user_version = 2;
";

/// 探针：v2 存档打开即迁到 v3——只加两列、旧行两列为空，已读字节**不清零**，
/// 其余数据一个字节不动；新列随后可写可读。
#[test]
fn a_v2_archive_gains_identity_and_state_columns_on_open() {
    let (_root, path) = temp();
    {
        let conn = rusqlite::Connection::open(&path).expect("建得出 v2 存档");
        conn.execute_batch(V2_SCHEMA).expect("v2 建表");
        conn.execute(
            "INSERT INTO source_offset (path, bytes, size, modified_us) VALUES ('/a.jsonl', 500, 800, ?1)",
            rusqlite::params![at(9, 30).timestamp_micros()],
        )
        .expect("写得进 v2 偏移");
        conn.execute(
            "INSERT INTO source_offset (path, bytes) VALUES ('/x.jsonl', 64)",
            [],
        )
        .expect("写得进老格式偏移");
        conn.execute_batch(&format!(
            "INSERT INTO usage_event VALUES ('/a.jsonl', 'm:1', 'sess-1', {at}, 'claude', 'opus', 10, 5, 0, 0);
             INSERT INTO usage_event_source VALUES ('claude', 'm:1', '/a.jsonl');
             INSERT INTO usage_bucket VALUES ({start}, 'claude', 'opus', 10, 5, 0, 0);
             INSERT INTO announced VALUES ('claude:turn-1');",
            at = at(10, 1).timestamp_micros(),
            start = TokenBucket::period_start(at(10, 1)).timestamp_micros(),
        ))
        .expect("写得进 v2 账本");
    }

    let store = store_at(&path);

    assert_eq!(query_int(&path, "PRAGMA user_version"), 3);
    assert_eq!(
        query_int(
            &path,
            "SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'schema_version'"
        ),
        3
    );
    assert_eq!(
        query_int(
            &path,
            "SELECT count(*) FROM source_offset WHERE identity IS NULL AND state IS NULL"
        ),
        2,
        "旧行的两列为空"
    );
    assert_eq!(
        store.offset("/a.jsonl"),
        Some(ReadOffset::with_stat(500, 800, at(9, 30))),
        "只加列：已读字节、大小、mtime 原样"
    );
    assert_eq!(store.offset("/x.jsonl"), Some(ReadOffset::new(64)));
    assert_eq!(
        store
            .usage_events()
            .iter()
            .map(|e| (
                e.source.as_str(),
                e.key.as_str(),
                e.session_id.as_deref(),
                e.input,
                e.output
            ))
            .collect::<Vec<_>>(),
        [("/a.jsonl", "m:1", Some("sess-1"), 10, 5)]
    );
    assert_eq!(
        query_int(&path, "SELECT sum(input + output) FROM usage_bucket"),
        15
    );
    assert_eq!(
        query_int(&path, "SELECT count(*) FROM usage_event_source"),
        1
    );
    assert!(store.announced().contains("claude:turn-1"));

    let full = ReadOffset::with_stat(900, 900, at(11, 0))
        .with_identity(Some(12345))
        .with_state(Some("s".to_string()));
    store.save_offset("/a.jsonl", full.clone());
    drop(store);
    assert_eq!(
        store_at(&path).offset("/a.jsonl"),
        Some(full),
        "新列落得了盘"
    );
}

/// v2 → v3 的迁移事务失败同样不是损坏：`source_offset` 已经有一列 `identity`，加列失败——
/// `open` 返回 `MigrationFailed`，不改名，文件仍是完整的 v2。
#[test]
fn a_failed_v2_migration_is_reported_and_leaves_the_file_at_v2() {
    let (root, path) = temp();
    {
        let conn = rusqlite::Connection::open(&path).expect("建得出 v2 存档");
        let _: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .expect("切得到 WAL");
        let schema = V2_SCHEMA.replace(
            "modified_us INTEGER);",
            "modified_us INTEGER, identity INTEGER);",
        );
        conn.execute_batch(&schema).expect("建得出多一列的 v2 表");
    }

    let error = SqliteStore::open(options(&path).on_corrupt(OnCorrupt::Discard))
        .err()
        .expect("迁移失败要报错，不能起空库");

    assert!(
        matches!(error, StoreError::MigrationFailed { .. }),
        "{error}"
    );
    assert!(
        !dir_entries(root.path())
            .iter()
            .any(|name| name.contains(".corrupt-")),
        "迁移失败不改名隔离：{:?}",
        dir_entries(root.path())
    );
    assert_eq!(query_int(&path, "PRAGMA user_version"), 2, "仍是完整的 v2");
}

#[test]
fn token_buckets_between_has_exclusive_upper_bound() {
    let (_root, path) = temp();
    store_contract::token_buckets_between_has_exclusive_upper_bound(&store_at(&path));
}

#[test]
fn bounded_speed_lookup_includes_start_excludes_end_and_preserves_deduplication() {
    let (_root, path) = temp();
    let store = store_at(&path);
    let first = event("/a.jsonl", "m:1", at(10, 0)).input(10).build();
    store.record_usage(&[
        first.clone(),
        first,
        event("/a.jsonl", "m:2", at(11, 0)).input(20).build(),
    ]);
    let events = store.usage_events_between(at(10, 0), at(11, 0));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].key, "m:1");
    assert!(store.usage_events_between(at(11, 0), at(10, 0)).is_empty());
}

#[test]
fn opening_a_locked_healthy_database_preserves_the_original_ledger() {
    let (root, path) = temp();
    let store = store_at(&path);
    store.mark_announced("history-before-lock");
    drop(store);
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let error = SqliteStore::open(options(&path))
        .err()
        .expect("锁超时必须报错");
    assert!(matches!(error, StoreError::Sqlite { .. }), "{error}");
    assert!(fs::read_dir(root.path()).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".corrupt-")
    }));
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    assert!(store_at(&path).announced().contains("history-before-lock"));
}
