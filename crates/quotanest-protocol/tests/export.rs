//! 导出物是否与库里的类型同步。
//!
//! `cargo run -p quotanest-protocol --bin export-schema` 只是把这里断言的内容写到磁盘；
//! 本测试挂掉就说明忘了重新导出，等价于 `git diff --exit-code protocol/schema` 非空。

use quotanest_protocol::{Beacon, HudEvent, Message, UsageReport};
use schemars::{JsonSchema, schema_for};
use ts_rs::{Config, TS};

mod common;
use common::repo_root;

fn read(relative: &str) -> String {
    common::read(relative, "先跑 export-schema")
}

fn assert_schema_current<T: JsonSchema>(relative: &str) {
    let schema = schema_for!(T);
    let mut expected = serde_json::to_string_pretty(&schema).unwrap();
    expected.push('\n');
    assert_eq!(
        read(relative),
        expected,
        "{relative} 过期了，重跑 export-schema"
    );
}

fn ts_config() -> Config {
    Config::new()
        .with_large_int("number")
        .with_out_dir(repo_root().join("protocol/ts"))
}

fn assert_ts_current<T: TS + ?Sized + 'static>() {
    let cfg = ts_config();
    let expected = <T as TS>::export_to_string(&cfg).unwrap();
    let relative = format!("protocol/ts/{}.ts", <T as TS>::ident(&cfg));
    assert_eq!(
        read(&relative),
        expected,
        "{relative} 过期了，重跑 export-schema"
    );
}

#[test]
fn usage_report_schema_is_up_to_date() {
    assert_schema_current::<UsageReport>("protocol/schema/usage-report.json");
}

#[test]
fn message_schema_is_up_to_date() {
    assert_schema_current::<Message>("protocol/schema/message.json");
}

#[test]
fn beacon_schema_is_up_to_date() {
    assert_schema_current::<Beacon>("protocol/schema/beacon.json");
}

#[test]
fn hud_event_schema_is_up_to_date() {
    assert_schema_current::<HudEvent>("protocol/schema/hud-event.json");
}

#[test]
fn typescript_bindings_are_up_to_date() {
    assert_ts_current::<UsageReport>();
    assert_ts_current::<Message>();
    assert_ts_current::<Beacon>();
    assert_ts_current::<HudEvent>();
}

/// 导出的 schema 必须把两个常量键钉成 const，否则消费方看不出它们不可变。
#[test]
fn constant_keys_are_declared_as_const_in_the_schema() {
    let beacon = read("protocol/schema/beacon.json");
    assert!(
        beacon.contains(r#""const": "quotanest-beacon""#),
        "{beacon}"
    );
    let report = read("protocol/schema/usage-report.json");
    assert!(report.contains(r#""const": 1"#), "{report}");
}
