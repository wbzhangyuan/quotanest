//! 时长的线上表示：JSON 里永远是整数秒（键名带 `Seconds` 后缀），
//! 内存里用 [`chrono::TimeDelta`]。不足一秒的部分**向零截断**，不四舍五入。

use chrono::TimeDelta;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serializer};

/// 可空时长的 serde 适配器：`None` 显式写出 `null`，不省略键。
pub mod optional_seconds {
    use super::*;

    /// 序列化成整数秒。
    pub fn serialize<S: Serializer>(
        value: &Option<TimeDelta>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => serializer.serialize_i64(value.num_seconds()),
            None => serializer.serialize_none(),
        }
    }

    /// 反序列化；缺键或 `null` 都是 `None`，浮点会向零截断。
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<TimeDelta>, D::Error> {
        let seconds = Option::<f64>::deserialize(deserializer)?;
        match seconds {
            Some(seconds) => TimeDelta::try_seconds(seconds.trunc() as i64)
                .map(Some)
                .ok_or_else(|| D::Error::custom(format!("duration out of range: {seconds}"))),
            None => Ok(None),
        }
    }
}
