//! 包一层 [`MemoryStore`]、在指定方法上挂回调的 [`Store`]。
//!
//! `Scheduler` 的用例要在真实调用序列上做断言（谁先谁后、并发交错），
//! 语义全部委托给 `MemoryStore`，只是想在几个方法的调用点上插一勾子。
//! 两份测试各自手写过一份 12 个方法全转发的壳，钩子位置不同；这里收成一份，
//! 调用方只配自己要的钩子，其余保持纯转发。

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use quotanest_protocol::models::{TokenBucket, UsageReport};

use crate::domain::{QuotaSample, UsageEvent};
use crate::ports::{ReadOffset, Store};
use crate::testing::MemoryStore;

/// 单参数、无返回值的钩子。
type Hook<T> = Box<dyn Fn(&T) + Send + Sync>;

/// 可选的调用点钩子，缺省不挂。
#[derive(Default)]
pub struct StoreHooks {
    /// 每次方法调用前触发一次，参数是这次调用的可读描述
    /// （形如 `"offset:/a.jsonl"`、`"recordUsage:2"`，无参数的方法只给方法名）。
    pub on_call: Option<Hook<str>>,

    /// `prune_announced` 转发给内层之前触发，参数是这次调用的 `keep` 集合。
    pub before_prune_announced: Option<Hook<BTreeSet<String>>>,

    /// `mark_announced` 转发给内层之后触发，参数是这次调用的键。
    pub after_mark_announced: Option<Hook<str>>,
}

/// 内层永远是 [`MemoryStore`]，挂钩子只为观测调用点，不改内层语义。
pub struct HookedStore {
    inner: MemoryStore,
    hooks: StoreHooks,
}

impl HookedStore {
    pub fn new(hooks: StoreHooks) -> Self {
        Self {
            inner: MemoryStore::new(),
            hooks,
        }
    }

    fn on_call(&self, description: impl Into<String>) {
        if let Some(hook) = &self.hooks.on_call {
            hook(&description.into());
        }
    }

    /// 测试钩子：账本里现存的全部事件，透传给内层 `MemoryStore`。
    pub fn usage_events(&self) -> Vec<UsageEvent> {
        self.inner.usage_events()
    }
}

impl Store for HookedStore {
    fn offset(&self, path: &str) -> Option<ReadOffset> {
        self.on_call(format!("offset:{path}"));
        self.inner.offset(path)
    }

    fn save_offset(&self, path: &str, offset: ReadOffset) {
        self.on_call(format!("saveOffset:{path}"));
        self.inner.save_offset(path, offset);
    }

    fn append_quota_samples(&self, samples: &[QuotaSample]) {
        self.on_call(format!("appendQuotaSamples:{}", samples.len()));
        self.inner.append_quota_samples(samples);
    }

    fn samples(&self, window_id: &str, since: DateTime<Utc>) -> Vec<QuotaSample> {
        self.on_call(format!("samples:{window_id}"));
        self.inner.samples(window_id, since)
    }

    fn announced(&self) -> BTreeSet<String> {
        self.on_call("announced");
        self.inner.announced()
    }

    fn mark_announced(&self, key: &str) {
        self.on_call(format!("markAnnounced:{key}"));
        self.inner.mark_announced(key);
        if let Some(hook) = &self.hooks.after_mark_announced {
            hook(key);
        }
    }

    fn prune_announced(&self, keep: &BTreeSet<String>) {
        self.on_call(format!("pruneAnnounced:{}", keep.len()));
        if let Some(hook) = &self.hooks.before_prune_announced {
            hook(keep);
        }
        self.inner.prune_announced(keep);
    }

    fn retained_report(&self) -> Option<UsageReport> {
        self.on_call("retainedReport");
        self.inner.retained_report()
    }

    fn retain(&self, report: &UsageReport) {
        self.on_call("retain");
        self.inner.retain(report);
    }

    fn record_usage(&self, events: &[UsageEvent]) {
        self.on_call(format!("recordUsage:{}", events.len()));
        self.inner.record_usage(events);
    }

    fn forget_source(&self, source: &str) {
        self.on_call(format!("forgetSource:{source}"));
        self.inner.forget_source(source);
    }

    fn token_buckets(&self, since: DateTime<Utc>) -> Vec<TokenBucket> {
        self.on_call("tokenBuckets");
        self.inner.token_buckets(since)
    }
}
