//! [`Store`] 端口的契约测试套件：五张表的读写语义，任何实现都要给出同样的答案。
//!
//! 每个 `pub fn` 对应一条用例，取 `&dyn Store` 跑断言；调用方负责造实现、包进
//! `#[test]`。账本那三条规则是重点：`record_usage` 以 `(vendor, key)` 幂等写、
//! `forget_source` 按来源集合撤回、桶只按精确增量变化不整桶重算。
//!
//! 只收「不依赖持久化细节」的用例——「关掉重开还在」这类只有真落盘的实现
//! （`SqliteStore`）才谈得上的语义不在这里。

use std::collections::BTreeMap;

use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use quotanest_protocol::models::{TokenBucket, UsageReport};

use crate::domain::{QuotaSample, UsageEvent};
use crate::ports::{ReadOffset, Store};

// ------------------------------------------------------------------ 测试工具

/// 造一条事件；只写这次测试关心的那几个字段。
struct Event {
    source: &'static str,
    key: &'static str,
    session_id: Option<&'static str>,
    at: DateTime<Utc>,
    vendor: &'static str,
    model: &'static str,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Event {
    fn new(source: &'static str, key: &'static str, at: DateTime<Utc>) -> Self {
        Self {
            source,
            key,
            session_id: None,
            at,
            vendor: "claude",
            model: "opus",
            input: 0,
            output: 0,
            cache_read: 0,
            cache_write: 0,
        }
    }

    fn session(mut self, session_id: &'static str) -> Self {
        self.session_id = Some(session_id);
        self
    }

    fn vendor(mut self, vendor: &'static str) -> Self {
        self.vendor = vendor;
        self
    }

    fn model(mut self, model: &'static str) -> Self {
        self.model = model;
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

    fn build(self) -> UsageEvent {
        UsageEvent {
            source: self.source.to_string(),
            key: self.key.to_string(),
            session_id: self.session_id.map(str::to_string),
            at: self.at,
            vendor: self.vendor.to_string(),
            model: self.model.to_string(),
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
        }
    }
}

fn event(source: &'static str, key: &'static str, at: DateTime<Utc>) -> Event {
    Event::new(source, key, at)
}

/// 2026-09-18 的某时某分。
fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, hour, minute, 0).unwrap()
}

/// 很早的一个下界，用来「取全部桶」。
fn epoch() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2000, 1, 1, 0, 0, 0).unwrap()
}

/// 把账本里的桶摊平成可直接比较的映射：桶键 → 四个计数。
fn snapshot_of(store: &dyn Store) -> BTreeMap<String, [u64; 4]> {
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
/// 四个计数全为 0 的桶不出现，与 Store 可以不返回空桶的约定一致。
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

fn total_of(store: &dyn Store) -> u64 {
    store
        .token_buckets(epoch())
        .iter()
        .map(TokenBucket::total)
        .sum()
}

/// 标准库没有随机数，这里用一个定死种子的 xorshift：要的是可复现，不是随机。
struct Xorshift(u64);

impl Xorshift {
    fn next_int(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

// ---------------------------------------------------------------- 读取偏移

/// 没存过时 offset 是 null。
pub fn offset_is_none_before_anything_is_saved(store: &dyn Store) {
    assert_eq!(store.offset("/a.jsonl"), None);
}

/// saveOffset 之后 offset 原样读回，文件身份与翻译状态随行往返。
pub fn save_offset_then_read_back_unchanged(store: &dyn Store) {
    store.save_offset("/a.jsonl", ReadOffset::new(100));
    assert_eq!(store.offset("/a.jsonl"), Some(ReadOffset::new(100)));

    // 身份取 u64 上限：inode 是无符号数，存进有符号整数列也要原样读回。
    let full = ReadOffset::with_stat(10, 20, Utc.with_ymd_and_hms(2026, 9, 18, 10, 0, 0).unwrap())
        .with_identity(Some(u64::MAX))
        .with_state(Some(r#"{"version":1}"#.to_string()));
    store.save_offset("/b.jsonl", full.clone());
    assert_eq!(store.offset("/b.jsonl"), Some(full));
}

/// 再存一次覆盖上一个偏移。
pub fn saving_again_overwrites_the_previous_offset(store: &dyn Store) {
    store.save_offset("/a.jsonl", ReadOffset::new(100));
    store.save_offset("/a.jsonl", ReadOffset::new(200));
    assert_eq!(store.offset("/a.jsonl"), Some(ReadOffset::new(200)));
}

// ---------------------------------------------------------------- 额度采样

/// 按 windowId 与 since 过滤，按 observedAt 升序。
pub fn samples_filter_by_window_and_since_sorted_by_observed_at(store: &dyn Store) {
    let t1 = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap();
    let t2 = Utc.with_ymd_and_hms(2026, 9, 2, 0, 0, 0).unwrap();
    let t3 = Utc.with_ymd_and_hms(2026, 9, 3, 0, 0, 0).unwrap();

    store.append_quota_samples(&[
        QuotaSample::new("five_hour", "claude", 50.0, t3, None),
        QuotaSample::new("five_hour", "claude", 80.0, t1, None),
        QuotaSample::new("seven_day", "claude", 90.0, t2, None),
        QuotaSample::new("five_hour", "claude", 60.0, t2, None),
    ]);

    let result = store.samples("five_hour", t1);

    assert_eq!(
        result
            .iter()
            .map(|sample| sample.observed_at)
            .collect::<Vec<_>>(),
        vec![t1, t2, t3]
    );
    assert!(result.iter().all(|sample| sample.window_id == "five_hour"));
}

/// since 排除严格早于它的采样，等于它的保留。
pub fn since_is_an_inclusive_lower_bound_for_samples(store: &dyn Store) {
    let t1 = Utc.with_ymd_and_hms(2026, 9, 1, 0, 0, 0).unwrap();
    let t2 = Utc.with_ymd_and_hms(2026, 9, 2, 0, 0, 0).unwrap();

    store.append_quota_samples(&[
        QuotaSample::new("w", "v", 10.0, t1, None),
        QuotaSample::new("w", "v", 20.0, t2, None),
    ]);

    let result = store.samples("w", t2);
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].observed_at, t2);
}

// -------------------------------------------------------------- 已宣布事件

/// 一开始是空的。
pub fn announced_starts_empty(store: &dyn Store) {
    assert!(store.announced().is_empty());
}

/// markAnnounced 加键。
pub fn mark_announced_adds_keys(store: &dyn Store) {
    store.mark_announced("claude:five_hour:low");
    store.mark_announced("codex:seven_day:exhausted");
    assert_eq!(
        store.announced(),
        ["claude:five_hour:low", "codex:seven_day:exhausted"]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
}

/// pruneAnnounced 删掉不在 keep 里的键。
pub fn prune_announced_drops_keys_outside_keep(store: &dyn Store) {
    store.mark_announced("a");
    store.mark_announced("b");
    store.mark_announced("c");

    store.prune_announced(&["b".to_string()].into_iter().collect());

    assert_eq!(
        store.announced(),
        ["b"].into_iter().map(str::to_string).collect()
    );
}

// -------------------------------------------------------------- 保留的报告

/// retain 之前 retainedReport 是 null。
pub fn retained_report_is_none_before_retain(store: &dyn Store) {
    assert!(store.retained_report().is_none());
}

/// retain 之后原样读回。
///
/// 端口取 `&UsageReport` 存的是副本，所以比值相等——报告是纯数据，值相等就是同一份。
pub fn retain_then_read_back_unchanged(store: &dyn Store) {
    let report = UsageReport::empty(Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap());

    store.retain(&report);

    assert_eq!(store.retained_report(), Some(report));
}

/// retain 取代上一份报告。
pub fn retain_replaces_the_previous_report(store: &dyn Store) {
    let first = UsageReport::empty(Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap());
    let second = UsageReport::empty(Utc.with_ymd_and_hms(2026, 9, 19, 0, 0, 0).unwrap());

    store.retain(&first);
    store.retain(&second);

    assert_eq!(store.retained_report(), Some(second));
}

// ------------------------------------------------------------- token 账本

/// 一开始是空的。
pub fn ledger_starts_empty(store: &dyn Store) {
    assert!(store.token_buckets(epoch()).is_empty());
}

/// `同一批事件喂两次，桶不变`。—— 幂等写这条规则由它钉住。
pub fn feeding_the_same_batch_twice_leaves_the_buckets_unchanged(store: &dyn Store) {
    let events = [
        event("/a.jsonl", "m:1", at(10, 1))
            .input(10)
            .output(5)
            .build(),
        event("/a.jsonl", "m:2", at(10, 2))
            .input(1)
            .cache_read(100)
            .build(),
    ];

    store.record_usage(&events);
    let first = snapshot_of(store);
    store.record_usage(&events);

    assert_eq!(
        snapshot_of(store),
        first,
        "(vendor, key) 已有且 source、session_id 之外八个字段全同就不动"
    );
    assert_eq!(total_of(store), 116);
}

/// `同键数值变了，桶按精确增量变化`。—— 增量改桶这条规则由它钉住。
pub fn a_changed_value_on_the_same_key_moves_the_bucket_by_the_exact_delta(store: &dyn Store) {
    store.record_usage(&[
        event("/a.jsonl", "m:1", at(10, 1)).input(10).build(),
        event("/a.jsonl", "m:2", at(10, 1)).input(7).build(),
    ]);
    assert_eq!(total_of(store), 17);

    // 同一条响应被重读时带上了更完整的 usage：差值进桶，不是再加一遍。
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(4)
        .build()]);

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].input, 17);
    assert_eq!(buckets[0].output, 4);
    assert_eq!(buckets[0].total(), 21);
}

/// 同键事件挪到另一个时间段，旧桶减掉、新桶加上。
pub fn moving_an_event_to_another_period_debits_the_old_bucket_and_credits_the_new(
    store: &dyn Store,
) {
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 20)).input(12).build()]);

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(
        buckets
            .iter()
            .map(|b| (b.start, b.total()))
            .collect::<Vec<_>>(),
        vec![(at(10, 15), 12)],
        "旧桶被减到 0，全 0 的桶不必返回"
    );
}

/// 同键值不同时取四项总和更大的那份，连同它的 `at`、`model`：旧值出旧桶、新值进新桶，
/// `source` 仍是首次读到的文件。
pub fn a_larger_total_from_a_second_source_replaces_the_event(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(2)
        .build()]);
    store.record_usage(&[event("/b.jsonl", "m:1", at(10, 20))
        .model("sonnet")
        .input(10)
        .output(8)
        .build()]);

    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].at, events[0].model.as_str(), events[0].output),
        (at(10, 20), "sonnet", 8),
        "总和更大的那份连同时间、模型一起取"
    );
    assert_eq!(events[0].source, "/a.jsonl", "source 保留首次读到的");
    assert_eq!(
        store
            .token_buckets(epoch())
            .iter()
            .map(|b| (b.start, b.model.clone(), b.total()))
            .collect::<Vec<_>>(),
        vec![(at(10, 15), "sonnet".to_string(), 18)],
        "旧值出旧桶、新值进新桶"
    );
}

/// 后读到的一份总和更小（先读到最终快照、后读到中间快照，或复制品晚于原件被列举）：
/// 事件与桶都不动；总和相等也保留已有的。来源集合照收，已有 `session_id` 为空时照补。
///
/// 反例：「新值覆盖」时最后读到的赢，账本取决于目录列举顺序。
pub fn a_smaller_total_from_a_later_copy_leaves_the_event_and_buckets_alone(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(8)
        .build()]);
    let before = snapshot_of(store);

    store.record_usage(&[event("/b.jsonl", "m:1", at(10, 20))
        .model("sonnet")
        .session("s2")
        .input(10)
        .output(2)
        .build()]);
    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].at, events[0].model.as_str(), events[0].output),
        (at(10, 1), "opus", 8),
        "总和更小的一份不覆盖"
    );
    assert_eq!(
        events[0].session_id.as_deref(),
        Some("s2"),
        "空的 session_id 照补"
    );
    assert_eq!(snapshot_of(store), before, "总和更小，桶不动");

    store.record_usage(&[event("/c.jsonl", "m:1", at(10, 30))
        .model("haiku")
        .input(9)
        .output(9)
        .build()]);
    assert_eq!(
        (usage_events()[0].at, usage_events()[0].model.clone()),
        (at(10, 1), "opus".to_string()),
        "总和相等保留已有的"
    );
    assert_eq!(snapshot_of(store), before, "总和相等，桶不动");

    // 来源集合收下了三个文件：三个都撤回才删。
    store.forget_source("/a.jsonl");
    store.forget_source("/b.jsonl");
    assert_eq!(usage_events().len(), 1);
    assert_eq!(snapshot_of(store), before, "还被 /c 持有，桶不动");
    store.forget_source("/c.jsonl");
    assert!(usage_events().is_empty());
    assert!(store.token_buckets(epoch()).is_empty());
}

/// forgetSource 把该来源的贡献清零，别的来源不受影响。
/// —— 按来源撤回这条规则由它钉住。
///
/// `usage_events` 不是 [`Store`] 的方法，是各实现另开的测试钩子（签名一致），
/// 这条用例要看事件表本身才能钉住「撤回的是一个来源，不是整台账本」。
pub fn forget_source_zeroes_that_sources_contribution_only(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    store.record_usage(&[
        event("/a.jsonl", "m:1", at(10, 1)).input(10).build(),
        event("/a.jsonl", "m:2", at(10, 20)).input(3).build(),
        event("/b.jsonl", "m:3", at(10, 1)).input(5).build(),
    ]);
    assert_eq!(total_of(store), 18);

    store.forget_source("/a.jsonl");

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(
        buckets
            .iter()
            .map(|b| (b.start, b.total()))
            .collect::<Vec<_>>(),
        vec![(at(10, 0), 5)],
        "撤回的是一个文件的贡献，不是整台账本"
    );
    assert_eq!(
        usage_events()
            .iter()
            .map(|e| e.source.clone())
            .collect::<std::collections::BTreeSet<_>>(),
        ["/b.jsonl".to_string()].into_iter().collect()
    );

    store.forget_source("/never-read.jsonl");
    assert_eq!(total_of(store), 5, "撤回没记过的来源是空操作");
}

/// 同一次响应被抄进两个文件（进 worktree、fork、子 agent）：`(vendor, key)` 相同就是
/// 同一条事件，只算一次；两个来源都撤回之后事件才消失。
pub fn the_same_key_from_two_sources_is_one_event_until_both_are_forgotten(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    let copy = |source: &'static str| event(source, "m:1", at(10, 1)).input(10).output(4).build();
    store.record_usage(&[copy("/a.jsonl")]);
    store.record_usage(&[copy("/b.jsonl")]);

    assert_eq!(usage_events().len(), 1, "同一次响应只有一条事件");
    assert_eq!(total_of(store), 14, "桶只加一次");
    assert_eq!(
        usage_events()[0].source,
        "/a.jsonl",
        "source 是首次读到它的文件"
    );

    store.forget_source("/a.jsonl");
    assert_eq!(usage_events().len(), 1, "还被 /b 持有，事件不动");
    assert_eq!(total_of(store), 14, "还被 /b 持有，桶不动");

    store.forget_source("/b.jsonl");
    assert!(usage_events().is_empty(), "来源集合空了，事件删掉");
    assert!(
        store.token_buckets(epoch()).is_empty(),
        "事件删掉后桶减到 0，全 0 的桶不必返回"
    );
}

/// 第二个来源带来同键不同值（流式快照更新）：按增量改桶、事件覆盖，但 `source`
/// 留着首次读到的那个；两个来源都进来源集合。
pub fn a_different_value_from_a_second_source_overwrites_but_keeps_the_first_source(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    store.record_usage(&[event("/a.jsonl", "m:1", at(10, 1)).input(10).build()]);
    store.record_usage(&[event("/b.jsonl", "m:1", at(10, 1))
        .input(10)
        .output(6)
        .build()]);

    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].source, "/a.jsonl", "source 保留首次读到的");
    assert_eq!((events[0].input, events[0].output), (10, 6), "值被覆盖");
    assert_eq!(total_of(store), 16, "差值进桶，不是再加一遍");

    // /a 还持有它：撤回 /b 不动事件，也不把值退回 /a 读到的那一版。
    store.forget_source("/b.jsonl");
    assert_eq!(usage_events().len(), 1);
    assert_eq!(total_of(store), 16);

    store.forget_source("/a.jsonl");
    assert!(usage_events().is_empty());
    assert!(store.token_buckets(epoch()).is_empty());
}

/// 复制品只差 `session_id`（fork、resume 把同一条消息抄进另一个会话的文件）：
/// `session_id` 与 `source` 一样只作信息、留首次读到的，不算值变化。事件不改写、桶不动，
/// 来源集合收下第二个文件；之后值真的变了，覆盖的也只是八个字段。
pub fn a_copy_differing_only_in_session_id_keeps_the_first_session_id(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    let copy = |source: &'static str, session: &'static str| {
        event(source, "m:1", at(10, 1))
            .session(session)
            .input(10)
            .output(4)
    };
    store.record_usage(&[copy("/a.jsonl", "s1").build()]);
    let before = snapshot_of(store);
    store.record_usage(&[copy("/b.jsonl", "s2").build()]);

    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].session_id.as_deref(),
        Some("s1"),
        "session_id 留首次读到的"
    );
    assert_eq!(events[0].source, "/a.jsonl");
    assert_eq!(
        snapshot_of(store),
        before,
        "只差 session_id 不算值变化，桶不动"
    );

    // 值真的变了：八个字段覆盖，source 与 session_id 仍是首次的。
    store.record_usage(&[copy("/c.jsonl", "s3").output(6).build()]);
    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].output, 6);
    assert_eq!(events[0].session_id.as_deref(), Some("s1"));
    assert_eq!(events[0].source, "/a.jsonl");
    assert_eq!(total_of(store), 16);

    // 来源集合收下了三个文件：撤回前两个事件仍在，三个都撤才删。
    store.forget_source("/a.jsonl");
    store.forget_source("/b.jsonl");
    assert_eq!(usage_events().len(), 1);
    store.forget_source("/c.jsonl");
    assert!(usage_events().is_empty());
    assert!(store.token_buckets(epoch()).is_empty());
}

/// 首次读到时 `session_id` 为空（旧 `store.json` 导入的行）：空是未知不是值，后读到的
/// 会话 id 把它补上，但不算值变化，桶不动；补上之后再来的会话 id 照旧留首次的。
pub fn a_missing_session_id_is_filled_by_a_later_copy(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    let copy = |source: &'static str| event(source, "m:1", at(10, 1)).input(10).output(4);
    store.record_usage(&[copy("/a.jsonl").build()]);
    let before = snapshot_of(store);
    store.record_usage(&[copy("/b.jsonl").session("s2").build()]);

    let events = usage_events();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].session_id.as_deref(),
        Some("s2"),
        "空的 session_id 被后读到的补上"
    );
    assert_eq!(events[0].source, "/a.jsonl");
    assert_eq!(snapshot_of(store), before, "补会话 id 不算值变化，桶不动");

    store.record_usage(&[copy("/c.jsonl").session("s3").build()]);
    assert_eq!(
        usage_events()[0].session_id.as_deref(),
        Some("s2"),
        "已有值就留首次的"
    );

    // 来源集合收下了三个文件。
    store.forget_source("/a.jsonl");
    store.forget_source("/b.jsonl");
    assert_eq!(usage_events().len(), 1);
    store.forget_source("/c.jsonl");
    assert!(usage_events().is_empty());
    assert!(store.token_buckets(epoch()).is_empty());
}

/// 没有全局 id 的兜底键 `n:` 必须带路径：两个文件同一行偏移是两次不同的响应。
///
/// 反例先行：不带路径的旧形状 `n:4096` 在 `(vendor, key)` 身份下会把两个文件的
/// 两次响应并成一条——所以 adapter 给的是 `n:<path>:<行偏移>`。
pub fn offset_keys_need_the_path_to_stay_apart(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    store.record_usage(&[
        event("/old-a.jsonl", "n:4096", at(9, 1)).input(5).build(),
        event("/old-b.jsonl", "n:4096", at(9, 1)).input(5).build(),
    ]);
    assert_eq!(
        usage_events().len(),
        1,
        "反例：不带路径的 n: 键跨文件撞成一条"
    );
    store.forget_source("/old-a.jsonl");
    store.forget_source("/old-b.jsonl");
    assert!(usage_events().is_empty());

    store.record_usage(&[
        event("/a.jsonl", "n:/a.jsonl:4096", at(10, 1))
            .input(5)
            .build(),
        event("/b.jsonl", "n:/b.jsonl:4096", at(10, 1))
            .input(7)
            .build(),
    ]);
    assert_eq!(usage_events().len(), 2, "带路径的 n: 键互不覆盖");
    assert_eq!(total_of(store), 12);

    store.forget_source("/a.jsonl");
    assert_eq!(total_of(store), 7, "撤回一个文件不碰另一个文件同偏移的那条");
}

/// 撤回后重读同一个文件，贡献恰好回到原样。
pub fn re_reading_a_forgotten_source_restores_the_exact_contribution(store: &dyn Store) {
    let reread = [
        event("/a.jsonl", "m:1", at(10, 1)).input(10).build(),
        event("/a.jsonl", "m:2", at(10, 20)).input(3).build(),
    ];
    store.record_usage(&reread);
    let before = snapshot_of(store);

    store.forget_source("/a.jsonl");
    assert!(store.token_buckets(at(10, 0)).is_empty());
    store.record_usage(&reread);

    assert_eq!(snapshot_of(store), before);
}

/// 随机若干次 record 与 forget 之后，每个桶都等于它的事件之和。
pub fn buckets_always_equal_the_sum_of_their_events_under_random_traffic(
    store: &dyn Store,
    usage_events: impl Fn() -> Vec<UsageEvent>,
) {
    let mut random = Xorshift(20260918);
    const SOURCES: [&str; 3] = ["/a.jsonl", "/b.jsonl", "/c.jsonl"];
    const MODELS: [&str; 2] = ["opus", "sonnet"];
    const VENDORS: [&str; 2] = ["claude", "codex"];

    for _ in 0..300 {
        if random.next_int(10) == 0 {
            store.forget_source(SOURCES[random.next_int(3) as usize]);
            continue;
        }
        // 键的取值范围小于轮数，才会不断撞上「同键重写」这条路径。
        let key = format!("m:{}", random.next_int(8));
        store.record_usage(&[UsageEvent {
            source: SOURCES[random.next_int(3) as usize].to_string(),
            key,
            session_id: None,
            at: at(10, random.next_int(60) as u32),
            vendor: VENDORS[random.next_int(2) as usize].to_string(),
            model: MODELS[random.next_int(2) as usize].to_string(),
            input: random.next_int(50) + 1,
            output: random.next_int(50),
            cache_read: random.next_int(50),
            cache_write: random.next_int(50),
        }]);
    }

    assert_eq!(snapshot_of(store), sum_of_events(&usage_events()));
}

/// 同名模型跨厂商分属不同的桶。
pub fn the_same_model_name_under_two_vendors_lands_in_different_buckets(store: &dyn Store) {
    store.record_usage(&[
        event("/a.jsonl", "k1", at(10, 1))
            .vendor("claude")
            .model("shared")
            .input(1)
            .build(),
        event("/a.jsonl", "k2", at(10, 1))
            .vendor("codex")
            .model("shared")
            .input(2)
            .build(),
    ]);

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(
        buckets
            .iter()
            .map(|b| (b.vendor.as_str(), b.model.as_str(), b.total()))
            .collect::<Vec<_>>(),
        vec![("claude", "shared", 1), ("codex", "shared", 2)]
    );
}

/// since 是包含下界。
pub fn token_buckets_since_is_an_inclusive_lower_bound(store: &dyn Store) {
    store.record_usage(&[
        event("/a.jsonl", "k1", at(10, 1)).input(1).build(),
        event("/a.jsonl", "k2", at(10, 16)).input(2).build(),
    ]);

    let buckets = store.token_buckets(at(10, 15));
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].start, at(10, 15));
}

/// 按 start 升序，同 start 内先 vendor 后 model。
pub fn token_buckets_are_ordered_by_start_then_vendor_then_model(store: &dyn Store) {
    store.record_usage(&[
        event("/a.jsonl", "k1", at(10, 16))
            .vendor("claude")
            .model("sonnet")
            .input(1)
            .build(),
        event("/a.jsonl", "k2", at(10, 1))
            .vendor("claude")
            .model("opus")
            .input(2)
            .build(),
        event("/a.jsonl", "k3", at(10, 1))
            .vendor("claude")
            .model("haiku")
            .input(3)
            .build(),
        event("/a.jsonl", "k4", at(10, 1))
            .vendor("anthropic")
            .model("sonnet")
            .input(4)
            .build(),
    ]);

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(
        buckets
            .iter()
            .map(|b| (b.start, b.vendor.as_str(), b.model.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (at(10, 0), "anthropic", "sonnet"),
            (at(10, 0), "claude", "haiku"),
            (at(10, 0), "claude", "opus"),
            (at(10, 15), "claude", "sonnet"),
        ]
    );
}

/// 本地时间的事件落进同一个 UTC 桶。
///
/// `UsageEvent.at` 是 `DateTime<Utc>`，所以先转到东八区再转回来造出
/// 「同一瞬间、另一种写法」。
pub fn events_written_in_another_time_zone_land_in_the_same_utc_bucket(store: &dyn Store) {
    let east8 = FixedOffset::east_opt(8 * 3600).unwrap();
    let elsewhere = at(10, 2).with_timezone(&east8).with_timezone(&Utc);

    store.record_usage(&[
        event("/a.jsonl", "k1", at(10, 1)).input(1).build(),
        event("/a.jsonl", "k2", elsewhere).input(2).build(),
    ]);

    let buckets = store.token_buckets(at(10, 0));
    assert_eq!(buckets.len(), 1, "同一瞬间的两个时区是同一个 15 分钟桶");
    assert_eq!(buckets[0].start, at(10, 0));
    assert_eq!(buckets[0].total(), 3);
}

/// 有界桶查询包含起点、不包含终点；空区间与反向区间不读出数据。
pub fn token_buckets_between_has_exclusive_upper_bound(store: &dyn Store) {
    store.record_usage(&[
        event("/range.jsonl", "range-1", at(10, 1)).input(1).build(),
        event("/range.jsonl", "range-2", at(10, 16))
            .input(2)
            .build(),
        event("/range.jsonl", "range-3", at(10, 31))
            .input(3)
            .build(),
    ]);
    let buckets = store.token_buckets_between(at(10, 15), at(10, 30));
    assert_eq!(buckets.len(), 1);
    assert_eq!(buckets[0].start, at(10, 15));
    assert_eq!(buckets[0].total(), 2);
    assert!(
        store
            .token_buckets_between(at(10, 15), at(10, 15))
            .is_empty()
    );
    assert!(
        store
            .token_buckets_between(at(10, 30), at(10, 15))
            .is_empty()
    );
}
