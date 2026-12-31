//! 多个集成测试文件共用的小 helper。
//!
//! 每个测试二进制各自 `mod common;`，用不到的函数会触发 dead_code 警告，
//! 因此整体放行；具体用了哪些由各文件自己 `use`。
#![allow(dead_code)]

use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::ports::Clock;
use quotanest_core::testing::{FakePlatform, FixedClock, ScriptedProcess};
use serde_json::{Map, Value, json};

/// 拼一个 UTC 时刻。各测试文件的具体日期各不相同，由调用方传入。
pub fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, hour, minute, second)
        .single()
        .unwrap()
}

/// 包一层 `FixedClock`，喂进去的时刻由调用方（各文件自己的 `observed_at`/`now`）决定。
pub fn fixed_clock(at: DateTime<Utc>) -> Arc<dyn Clock> {
    Arc::new(FixedClock::new(at))
}

/// 挂了单条脚本的假平台，可执行文件路径由调用方传入。
pub fn scripted_platform(executable: &str, engine: Arc<ScriptedProcess>) -> Arc<FakePlatform> {
    Arc::new(
        FakePlatform::builder()
            .fixed_script(executable, engine)
            .build(),
    )
}

/// JSON 字面量断言是对象，取出 `Map`。
pub fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("字面量写的是对象")
}

/// 引擎收到的每条消息，解成 JSON 对象。
pub fn written(engine: &ScriptedProcess) -> Vec<Map<String, Value>> {
    engine
        .stdin_lines()
        .iter()
        .map(|line| object(serde_json::from_str(line).expect("写出去的都是 JSON")))
        .collect()
}

/// 带错误码的 JSON-RPC 错误响应行，各文件用的错误码不同，由调用方传入。
pub fn error_line(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}
