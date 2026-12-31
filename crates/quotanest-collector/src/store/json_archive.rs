//! 旧存档 `store.json` 的**只读**解析器。
//!
//! 仓库里已经没有任何写 JSON 的代码：落盘一律走
//! [`crate::store::sqlite_store::SqliteStore`]，这个文件只在
//! 「首次打开 sqlite 时把旧存档导进去」那一次用到。
//!
//! 容错语义照旧（docs/09「从 store.json 导入」要求导入沿用它）：
//!
//! - 缺键、显式 `null`、空文件都当作「这张表是空的」，不算坏；
//! - 某张表类型不对、某条记录解不出来：**整份拒绝**，由调用方决定怎么办，
//!   不留半份状态；
//! - 老偏移只有 `bytes`（没有 `size` / `modified`）照样读得回来；
//! - 桶的 `start` 未对齐时重新对齐，两条落在同一个对齐键上的桶**合并**而不是
//!   相互覆盖；四个计数全 0 的桶丢掉。
//! - 事件以 `(source, key)` 去重，后出现的覆盖先出现的；旧格式没记会话 id，
//!   读出来的事件 `session_id` 一律是 `None`。

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use quotanest_core::domain::{QuotaSample, UsageEvent};
use quotanest_core::ports::ReadOffset;
use quotanest_protocol::models::{TokenBucket, TokenDelta, UsageReport};
use serde::Deserialize;
use serde_json::{Map, Value};

/// 旧存档的默认文件名。只用来找它、改名它，永远不写它。
pub const JSON_FILE_NAME: &str = "store.json";

/// 桶表的键：`(15 分钟 UTC 起点, vendor, model)`。
///
/// 起点放在最前面，[`BTreeMap`] 的遍历顺序正好就是端口要求的
/// 「按 start 升序，同 start 内先 vendor 后 model」。
type BucketKey = (DateTime<Utc>, String, String);

/// 从一份 `store.json` 解析出来的六张表。顺序即导入顺序，没有别的含义。
#[derive(Debug, Default, PartialEq)]
pub struct ParsedArchive {
    /// 来源文件 → 读取偏移。
    pub offsets: BTreeMap<String, ReadOffset>,
    /// 额度采样，保持文件里的顺序。
    pub samples: Vec<QuotaSample>,
    /// 已宣布过的事件键。
    pub announced: BTreeSet<String>,
    /// 上次发出的报告；文件里缺键或为 `null` 时是 `None`。
    pub report: Option<UsageReport>,
    /// 账本事件，已按 `(source, key)` 去重并排序。
    pub events: Vec<UsageEvent>,
    /// 账本的派生桶，已对齐、已合并、已丢掉全 0 的，按桶键排序。
    ///
    /// **导入时不信它**：桶由事件重算，这一份只用来比对。
    pub buckets: Vec<TokenBucket>,
}

/// 把一份 `store.json` 的正文解析成六张表。
///
/// 空文件与只有空白的文件返回一份空的 [`ParsedArchive`]（「没有可用的存档」不是
/// 错误）；任何不合格的地方返回 `Err(理由)`，由调用方整份拒绝。
pub fn parse_archive(text: &str) -> Result<ParsedArchive, String> {
    if text.trim().is_empty() {
        return Ok(ParsedArchive::default());
    }

    let root: Value = serde_json::from_str(text).map_err(|error| format!("畸形 JSON：{error}"))?;
    let Value::Object(root) = root else {
        return Err("store 的根不是 JSON 对象".to_string());
    };

    let mut offsets = BTreeMap::new();
    for (key, value) in map_of(root.get("offsets"))? {
        if !value.is_object() {
            return Err("offsets 的值不是对象".to_string());
        }
        let offset = ReadOffset::deserialize(value)
            .map_err(|error| format!("offsets 里有解不出来的记录：{error}"))?;
        offsets.insert(key.clone(), offset);
    }

    let mut samples = Vec::new();
    for item in list_of(root.get("samples"))? {
        let sample = QuotaSample::deserialize(object_of(item)?)
            .map_err(|error| format!("samples 里有解不出来的记录：{error}"))?;
        samples.push(sample);
    }

    let mut announced = BTreeSet::new();
    for item in list_of(root.get("announced"))? {
        let Value::String(key) = item else {
            return Err("announced 里有非字符串".to_string());
        };
        announced.insert(key.clone());
    }

    let report = match root.get("report") {
        None | Some(Value::Null) => None,
        Some(item) => Some(
            UsageReport::deserialize(object_of(item)?)
                .map_err(|error| format!("report 解不出来：{error}"))?,
        ),
    };

    // `(source, key)` 是账本的唯一键，同键的后一条覆盖前一条。
    let mut events: BTreeMap<(String, String), UsageEvent> = BTreeMap::new();
    for item in list_of(root.get("events"))? {
        let record = EventRecord::deserialize(object_of(item)?)
            .map_err(|error| format!("events 里有解不出来的记录：{error}"))?;
        let event = record.into_event();
        events.insert((event.source.clone(), event.key.clone()), event);
    }

    let mut buckets: BTreeMap<BucketKey, TokenBucket> = BTreeMap::new();
    for item in list_of(root.get("buckets"))? {
        let bucket = TokenBucket::deserialize(object_of(item)?)
            .map_err(|error| format!("buckets 里有解不出来的记录：{error}"))?;
        if bucket.total() == 0 {
            continue;
        }
        // 起点重新对齐一次：文件正常时两者本来就相同，但文件被手改或外部损坏时，
        // 未对齐的 start 会一路漏进报告（协议规定 TokenBucket.start 已对齐）。
        // 两条落在同一个对齐键上的桶要合并而不是相互覆盖，免得静默吞掉 token。
        let start = TokenBucket::period_start(bucket.start);
        let key = (start, bucket.vendor.clone(), bucket.model.clone());
        let base = buckets
            .get(&key)
            .cloned()
            .unwrap_or_else(|| TokenBucket::empty(start, &bucket.vendor, &bucket.model));
        let merged = base.add(TokenDelta {
            input: bucket.input,
            output: bucket.output,
            cache_read: bucket.cache_read,
            cache_write: bucket.cache_write,
        });
        buckets.insert(key, merged);
    }

    Ok(ParsedArchive {
        offsets,
        samples,
        announced,
        report,
        events: events.into_values().collect(),
        buckets: buckets.into_values().collect(),
    })
}

/// 账本事件在旧存档里的形状，九个键（没有会话 id）。四个计数缺键时当 0。
///
/// 字符串用 [`Cow`]：serde 读盘时走 `Owned`，这里不为一次导入多复制一遍。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EventRecord<'a> {
    source: Cow<'a, str>,
    key: Cow<'a, str>,
    #[serde(with = "quotanest_protocol::datetime::required")]
    at: DateTime<Utc>,
    vendor: Cow<'a, str>,
    model: Cow<'a, str>,
    #[serde(default)]
    input: u64,
    #[serde(default)]
    output: u64,
    #[serde(default)]
    cache_read: u64,
    #[serde(default)]
    cache_write: u64,
}

impl EventRecord<'_> {
    fn into_event(self) -> UsageEvent {
        UsageEvent {
            source: self.source.into_owned(),
            key: self.key.into_owned(),
            // 旧的 `store.json` 没记会话 id，导进来的行一律为空。
            session_id: None,
            at: self.at,
            vendor: self.vendor.into_owned(),
            model: self.model.into_owned(),
            input: self.input,
            output: self.output,
            cache_read: self.cache_read,
            cache_write: self.cache_write,
        }
    }
}

/// 缺键或 `null` 当空对象；不是对象就是坏的。
fn map_of(value: Option<&Value>) -> Result<&Map<String, Value>, String> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    match value {
        None | Some(Value::Null) => Ok(EMPTY.get_or_init(Map::new)),
        Some(Value::Object(map)) => Ok(map),
        Some(_) => Err("期望一个 JSON 对象".to_string()),
    }
}

/// 缺键或 `null` 当空数组；不是数组就是坏的。
fn list_of(value: Option<&Value>) -> Result<&[Value], String> {
    match value {
        None | Some(Value::Null) => Ok(&[]),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err("期望一个 JSON 数组".to_string()),
    }
}

/// 数组里的一项必须是对象。
fn object_of(value: &Value) -> Result<&Value, String> {
    if value.is_object() {
        Ok(value)
    } else {
        Err("期望一个 JSON 对象".to_string())
    }
}
