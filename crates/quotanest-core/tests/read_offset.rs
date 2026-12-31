//! `ReadOffset` 的 JSON 往返用例。
//!
//! 重点是两条存档格式规则：只有 `bytes` 的老格式要能读；`size` 与 `modified`
//! 为空时**不写这两个键**——这一条与同在存档里的 `QuotaSample`
//! （`resetAt` 为空也显式写 `null`）相反，容易照抄错。

use chrono::{TimeZone, Utc};
use quotanest_core::ports::ReadOffset;
use serde_json::json;

/// `ReadOffset 的 JSON 往返` / 「bytes 往返不变」。
#[test]
fn read_offset_bytes_round_trips() {
    let offset = ReadOffset::new(12345);
    let decoded: ReadOffset =
        serde_json::from_value(serde_json::to_value(&offset).unwrap()).unwrap();
    assert_eq!(decoded, offset);
    assert_eq!(decoded.bytes, 12345);
}

/// `ReadOffset 的 JSON 往返` / 「size 与 modified 往返不变，只有 bytes 的老格式也能读」。
#[test]
fn read_offset_size_and_modified_round_trip_and_legacy_json_still_reads() {
    let offset =
        ReadOffset::with_stat(10, 20, Utc.with_ymd_and_hms(2026, 9, 18, 10, 0, 0).unwrap());
    let encoded = serde_json::to_value(&offset).unwrap();
    let decoded: ReadOffset = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(decoded, offset);
    // 时间永远是 UTC，由类型保证。
    assert_eq!(
        encoded,
        json!({"bytes": 10, "size": 20, "modified": "2026-09-18T10:00:00.000000Z"})
    );
    // 只有 bytes 的老格式也能读。
    let legacy: ReadOffset = serde_json::from_value(json!({"bytes": 5})).unwrap();
    assert_eq!(legacy, ReadOffset::new(5));
}

/// `size` 与 `modified` 为空时不写这两个键。
#[test]
fn read_offset_omits_absent_size_and_modified_keys() {
    assert_eq!(
        serde_json::to_value(ReadOffset::new(5)).unwrap(),
        json!({"bytes": 5})
    );
}

/// `bytes` 与 `size` 是 `u64`，所以要钉住边界——负数与小数一律**解析报错**，
/// 绝不回绕成巨大的正数，
/// 免得一个坏掉的 Store 文件把「从第 18446744073709551615 字节读起」喂进增量读。
#[test]
fn read_offset_rejects_negative_and_fractional_byte_counts() {
    let negative = serde_json::from_value::<ReadOffset>(json!({"bytes": -1})).unwrap_err();
    assert!(
        negative.to_string().contains("invalid value: integer `-1`"),
        "负数该报错而不是回绕：{negative}"
    );
    let negative_size =
        serde_json::from_value::<ReadOffset>(json!({"bytes": 1, "size": -1})).unwrap_err();
    assert!(
        negative_size
            .to_string()
            .contains("invalid value: integer `-1`")
    );
    assert!(serde_json::from_value::<ReadOffset>(json!({"bytes": 1.5})).is_err());
    // 超出 u64 的整数同样报错，不截断。
    assert!(serde_json::from_str::<ReadOffset>(r#"{"bytes": 18446744073709551616}"#).is_err());
}
