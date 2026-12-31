//! 按调用方提供的本地日历边界汇总历史桶；不读取时钟、时区或存储。

use chrono::{DateTime, TimeDelta, Utc};
use quotanest_protocol::models::TokenBucket;

pub struct UsageHistogramQuery {
    boundaries: Vec<DateTime<Utc>>,
    vendors: Vec<String>,
}

/// 主界面的四维历史明细；复用柱图的范围验证，不暴露原始事件与来源路径。
pub struct UsageHistoryQuery(UsageHistogramQuery);

impl UsageHistoryQuery {
    pub fn new(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Self, String> {
        UsageHistogramQuery::new(vec![start, end], vec![]).map(Self)
    }

    pub fn since(&self) -> DateTime<Utc> {
        self.0.since()
    }

    pub fn until(&self) -> DateTime<Utc> {
        self.0.until()
    }

    pub fn select(&self, buckets: Vec<TokenBucket>) -> Vec<TokenBucket> {
        buckets
            .into_iter()
            .filter(|bucket| bucket.start >= self.since() && bucket.start < self.0.boundaries[1])
            .collect()
    }
}

impl UsageHistogramQuery {
    pub fn new(boundaries: Vec<DateTime<Utc>>, vendors: Vec<String>) -> Result<Self, String> {
        if !(2..=33).contains(&boundaries.len())
            || boundaries.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err("用量范围需包含 1 至 32 个有序区间".into());
        }
        if boundaries[boundaries.len() - 1] - boundaries[0] > TimeDelta::days(367) {
            return Err("用量查询范围不能超过一年".into());
        }
        Ok(Self {
            boundaries,
            vendors,
        })
    }

    pub fn since(&self) -> DateTime<Utc> {
        self.boundaries[0]
    }

    pub fn until(&self) -> DateTime<Utc> {
        *self.boundaries.last().expect("边界已经验证")
    }

    /// 左闭右开；缺失桶补零，厂商列表为空时全部为零。
    pub fn aggregate(&self, buckets: &[TokenBucket]) -> Vec<u64> {
        let mut totals = vec![0_u64; self.boundaries.len() - 1];
        for bucket in buckets {
            if !self.vendors.contains(&bucket.vendor) {
                continue;
            }
            let upper = self.boundaries.partition_point(|at| *at <= bucket.start);
            if upper == 0 || upper >= self.boundaries.len() {
                continue;
            }
            totals[upper - 1] = totals[upper - 1].saturating_add(bucket_total(bucket));
        }
        totals
    }
}

/// 一个桶的 Token 总数：四项互斥计数直接相加，饱和不回绕。
/// 这是 core 里唯一的求和实现，今日 Token 与历史柱图都用它。
pub fn bucket_total(bucket: &TokenBucket) -> u64 {
    [
        bucket.input,
        bucket.output,
        bucket.cache_read,
        bucket.cache_write,
    ]
    .into_iter()
    .fold(0_u64, u64::saturating_add)
}
