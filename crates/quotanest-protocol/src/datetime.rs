//! 时间的线上表示。
//!
//! 线上格式恒为 UTC、末尾 `Z`、**小数恒为六位**（微秒）：
//! `2026-09-19T05:54:34.000000Z`、`2026-09-19T05:54:34.583134Z`。
//!
//! 精度上限是微秒：多出来的位**直接截断**，不是四舍五入。chrono 存得下纳秒，
//! 所以 [`parse`] 也必须把亚微秒截掉——不是为了渲染（[`format`] 自己就会截），
//! 而是为了让 `DateTime` 的**相等比较**成立：配方层用 `==` 比文件 mtime 判断
//! 「文件变没变」，往返一趟值就变的话，每次重启都会被判成全部文件都变了。
//!
//! **写极严、读极松**，两侧不对称是有意的：
//!
//! - [`format`] 只产出一种形状。写出去的东西会变成别人的输入，多一种形状就多一份
//!   下游的麻烦。
//! - [`parse`] 尽量吃：带 `Z` 的、带 `+08:00` 的、不带时区的、0/1/3/6/9 位小数的
//!   都认。它面对的是**不受本仓库控制的输入**——Claude 的转录、Codex 的 rollout、
//!   更早版本写下的存档。
//!
//! [`format`] 的输出只供展示。持久化的键与 id 一律用微秒 epoch 整数
//! （[`DateTime::timestamp_micros`]），不要拼进格式化后的字符串：
//! 一旦展示格式成为身份标识的一部分，它就再也改不动了。

use chrono::{DateTime, NaiveDateTime, SecondsFormat, TimeZone, Timelike, Utc};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serializer};

/// 不带时区的回退格式，按 UTC 解释。线协议里只应出现带 `Z` 的写法，这条分支只是容错；
/// 刻意选 UTC 而不是本机时区，同一个字符串才能在任何机器上解析成同一个瞬间。
const NAIVE_FORMATS: [&str; 4] = [
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y-%m-%dT%H:%M",
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%d %H:%M",
];

/// 按线上形状格式化：UTC、末尾 `Z`、恒六位小数。
///
/// 亚微秒直接截断——精度上限是微秒，多出来的位在线上没有意义。
/// `SecondsFormat::Micros` 正好就是这个语义，闰秒也照 chrono 的规则写成
/// `23:59:60.xxxxxx`（秒记 59、纳秒进到第二个 10^9 的那种值，chrono 自己认得）。
///
/// 输出只供展示，不是身份标识。要拿时刻当键、当 id，
/// 一律用 [`DateTime::timestamp_micros`] 的整数，见模块文档。
pub fn format(value: &DateTime<Utc>) -> String {
    value.to_rfc3339_opts(SecondsFormat::Micros, true)
}

/// 解析一个时间字符串。带偏移量（`Z` 或 `+08:00`）、不带小数、任意位数小数都能
/// 吃下；不带时区的写法按 UTC 解释。
///
/// 小数多于六位时截断到微秒（`.123456789Z` → `.123456Z`）；少于六位按数值补零
/// （`.1` 就是 100000 微秒，写回去是 `.100000Z`）。
pub fn parse(text: &str) -> Result<DateTime<Utc>, String> {
    if let Ok(value) = DateTime::parse_from_rfc3339(text) {
        return Ok(truncate_to_micros(value.with_timezone(&Utc)));
    }
    for format in NAIVE_FORMATS {
        if let Ok(naive) = NaiveDateTime::parse_from_str(text, format) {
            return Ok(truncate_to_micros(Utc.from_utc_datetime(&naive)));
        }
    }
    Err(format!("invalid ISO 8601 date-time: {text}"))
}

/// 把亚微秒的部分抹掉，对齐线上的微秒精度。
///
/// 不对纳秒取模：闰秒的纳秒值超过 10^9，`with_nanosecond` 照收，取模反而会把闰秒抹平。
///
/// 用 `expect` 而不是 `unwrap_or(value)`：后者在一条**必须截断**的路径上，
/// 兜底方向是反的——真走到 `None` 会静默交回**没截断**的值，
/// 而调用方（比如配方层用 `==` 比文件 mtime）正指望它已经截过。
/// 这条分支实际走不到：`with_nanosecond` 接受 `0..2×10^9`，
/// 而 `nanos - nanos % 1_000` 恒在这个区间内。走到了就是 chrono 换了语义，
/// 那时候响亮地停下来，比悄悄返回一个不满足约定的值好。
fn truncate_to_micros(value: DateTime<Utc>) -> DateTime<Utc> {
    let nanos = value.nanosecond();
    value
        .with_nanosecond(nanos - nanos % 1_000)
        .expect("nanos - nanos % 1_000 恒在 with_nanosecond 接受的区间内")
}

/// 必填时间字段的 serde 适配器。
pub mod required {
    use super::*;

    /// 序列化成 `2026-09-19T05:54:34.583134Z` 这一种形状，见 [`super::format`]。
    pub fn serialize<S: Serializer>(
        value: &DateTime<Utc>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::format(value))
    }

    /// 反序列化，容错见 [`super::parse`]。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<DateTime<Utc>, D::Error> {
        let text = String::deserialize(deserializer)?;
        super::parse(&text).map_err(D::Error::custom)
    }
}

/// 可空时间字段的 serde 适配器：null 写成 `null`，不会被省略。
pub mod optional {
    use super::*;

    /// 序列化；`None` 显式写出 `null`。
    pub fn serialize<S: Serializer>(
        value: &Option<DateTime<Utc>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.serialize_str(&super::format(value)),
            None => serializer.serialize_none(),
        }
    }

    /// 反序列化；缺键或 `null` 都是 `None`。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<DateTime<Utc>>, D::Error> {
        let text = Option::<String>::deserialize(deserializer)?;
        match text {
            Some(text) => super::parse(&text).map(Some).map_err(D::Error::custom),
            None => Ok(None),
        }
    }
}
