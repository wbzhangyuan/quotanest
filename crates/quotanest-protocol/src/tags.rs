//! 只在线上出现的常量键。
//!
//! `schemaVersion`、Beacon 的 `type` 与 `protocolVersion` 序列化时取值恒定，
//! 解析时不参与判断。用零大小的标签类型表达：字段仍然参与 derive
//! （serde / schemars / ts-rs 三者因此不会各写一份），但不占内存，
//! 也不需要构造时传参。

use std::fmt;

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{Error as _, IgnoredAny};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

use crate::messages::Protocol;

/// 版本号标签：序列化恒为 [`Protocol::VERSION`]，反序列化时读到什么都忽略。
///
/// 用在 `UsageReport.schemaVersion` 与 `Beacon.protocolVersion` 上——两处解析时
/// 都不读这个键，旧报文因此仍然能解析。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, TS)]
#[ts(type = "1")]
pub struct VersionTag;

impl VersionTag {
    /// 该标签序列化出的值。
    pub const VALUE: u32 = Protocol::VERSION;
}

impl JsonSchema for VersionTag {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("VersionTag")
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "integer", "const": Self::VALUE })
    }
}

impl fmt::Display for VersionTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Self::VALUE)
    }
}

impl Serialize for VersionTag {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for VersionTag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(deserializer)?;
        Ok(Self)
    }
}

/// Beacon 帧的 `type` 常量：序列化恒为 [`Protocol::BEACON_TYPE`]，
/// 反序列化时值对不上就报错——`Beacon::decode` 据此返回 `None`，
/// 局域网里别的程序的广播不会被当成信标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, TS)]
#[ts(type = "\"quotanest-beacon\"")]
pub struct BeaconTag;

impl BeaconTag {
    /// 该标签序列化出的值。
    pub const VALUE: &'static str = Protocol::BEACON_TYPE;
}

impl JsonSchema for BeaconTag {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("BeaconTag")
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string", "const": Self::VALUE })
    }
}

impl fmt::Display for BeaconTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(Self::VALUE)
    }
}

impl Serialize for BeaconTag {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for BeaconTag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        if text == Self::VALUE {
            Ok(Self)
        } else {
            Err(D::Error::custom(format!(
                "not a {} frame: {text}",
                Self::VALUE
            )))
        }
    }
}
