//! 两家 adapter 共用的 JSON 取值小工具。
//!
//! 只做「读一个字段、给出能直接用的 Rust 值」，不认识任何一家转录/协议的具体形状；
//! 认识形状的翻译逻辑留在各自的 `activity.rs` / `quota.rs` 里。

use chrono::{DateTime, Utc};
use quotanest_protocol::datetime;
use serde_json::{Map, Value};

/// 时间一律转 UTC：证据的 `at`、没有 uuid 时拼出来的 turnId 等都要跨轮次稳定。
///
/// 走协议包的 [`datetime::parse`]：小数位与截断规则只此一处，自己写一份迟早走样。
pub(crate) fn time_of(value: Option<&Value>) -> Option<DateTime<Utc>> {
    match value {
        Some(Value::String(text)) => datetime::parse(text).ok(),
        _ => None,
    }
}

/// 非空字符串，其余（null、空串、别的类型）一律 `None`。
pub(crate) fn text_of(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// JSON 对象，不是对象就 `None`。
pub(crate) fn object_of(value: Option<&Value>) -> Option<&Map<String, Value>> {
    match value {
        Some(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// 这个键在不在、且不是 JSON null。
pub(crate) fn is_present(value: Option<&Value>) -> bool {
    matches!(value, Some(value) if !value.is_null())
}

/// 缺失或不是数字的用量计 0，不四舍五入。
///
/// 向零截断，不四舍五入。证据的计数是 `u64`，负数没有位置，钳到 0——
/// 真机转录里的 usage 从不为负，这一支只是把类型上的空洞堵住。
pub(crate) fn int_of(value: Option<&Value>) -> u64 {
    let Some(Value::Number(number)) = value else {
        return 0;
    };
    if let Some(value) = number.as_u64() {
        return value;
    }
    if let Some(value) = number.as_i64() {
        return value.max(0) as u64;
    }
    match number.as_f64() {
        Some(value) if value > 0.0 => value.trunc() as u64,
        _ => 0,
    }
}

/// 裁首尾空白，**外加 U+FEFF（BOM）**——`char::is_whitespace` 不认 BOM，
/// 而它在文本里是不可见的脏字符。规则与 core 的 `turn_state_machine` 里那份 `trim` 相同。
pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

/// 路径末段，兼容反斜杠。
pub(crate) fn basename(path: &str) -> &str {
    match path.rfind(['/', '\\']) {
        None => path,
        Some(index) => &path[index + 1..],
    }
}

/// 文件名主干：末段去掉扩展名。
pub(crate) fn stem(path: &str) -> String {
    let name = basename(path);
    match name.rfind('.') {
        Some(index) if index > 0 => name[..index].to_string(),
        _ => name.to_string(),
    }
}
