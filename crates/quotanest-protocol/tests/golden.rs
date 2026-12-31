//! 黄金夹具比对：`protocol/fixtures/` 是线协议字节形状的基准，本测试只读夹具，
//! 断言字节级相等。
//!
//! **它钉的是形状不是值**：键名、键序、null 策略、时间与数字的打印形状都能抓，
//! 但把夹具里的端口号改掉它照样全绿。值的正确性靠 review 与 diff 可见性守护。

use quotanest_protocol::{Beacon, HudEvent, Message, UsageReport};
use serde::Serialize;
use serde::de::DeserializeOwned;

mod common;

fn read_fixture(name: &str) -> String {
    common::read(&format!("protocol/fixtures/{name}"), "夹具应当已随仓库提交")
}

/// 文档形态的夹具：缩进两格，末尾一个换行。便于 review 与 diff。
fn pretty(value: &impl Serialize) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("序列化不会失败");
    text.push('\n');
    text
}

/// 读夹具 → 反序列化 → 重新美化输出 → 与原文件字节相等。
fn assert_round_trip<T: DeserializeOwned + Serialize>(name: &str) {
    let expected = read_fixture(name);
    let value: T =
        serde_json::from_str(&expected).unwrap_or_else(|err| panic!("{name} 解析失败: {err}"));
    let actual = pretty(&value);
    assert_eq!(actual, expected, "{name} 的字节与夹具不一致");
}

#[test]
fn report_full_matches_fixture_bytes() {
    assert_round_trip::<UsageReport>("report-full.json");
}

#[test]
fn report_empty_matches_fixture_bytes() {
    assert_round_trip::<UsageReport>("report-empty.json");
}

#[test]
fn event_turn_completed_matches_fixture_bytes() {
    assert_round_trip::<HudEvent>("event-turn-completed.json");
}

#[test]
fn event_quota_low_matches_fixture_bytes() {
    assert_round_trip::<HudEvent>("event-quota-low.json");
}

#[test]
fn beacon_matches_fixture_bytes() {
    assert_round_trip::<Beacon>("beacon.json");
}

/// `wire-frames.jsonl` 每行都是一帧的紧凑编码；前七行是 `Message`，第八行是 `Beacon`。
#[test]
fn wire_frames_match_fixture_bytes() {
    let text = read_fixture("wire-frames.jsonl");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 8, "帧夹具应有 8 行");

    let expected_types = ["auth", "ping", "pong", "hello", "report", "event", "error"];
    for (index, line) in lines[..7].iter().enumerate() {
        let message = Message::decode(line)
            .unwrap_or_else(|err| panic!("第 {} 行解码失败: {err}", index + 1));
        assert_eq!(
            message.type_name(),
            expected_types[index],
            "第 {} 行的种类不对",
            index + 1
        );
        assert_eq!(
            message.encode(),
            *line,
            "第 {} 行重新编码的字节与夹具不一致",
            index + 1
        );
    }

    let beacon = Beacon::decode(lines[7]).expect("第 8 行应是广播帧");
    assert_eq!(
        beacon.encode(),
        lines[7],
        "第 8 行重新编码的字节与夹具不一致"
    );
}

/// 夹具里的 `report` 帧与 `report-full.json` 是同一份数据，只是编码紧凑。
#[test]
fn report_frame_carries_the_same_report_as_the_document_fixture() {
    let text = read_fixture("wire-frames.jsonl");
    let line = text.lines().nth(4).expect("第 5 行是 report 帧");
    let Message::Report { report } = Message::decode(line).expect("report 帧应能解码") else {
        panic!("第 5 行不是 report 帧");
    };
    let document: UsageReport =
        serde_json::from_str(&read_fixture("report-full.json")).expect("报告夹具应能解析");
    assert_eq!(report, document);
}

/// 同理，`event` 帧与 `event-turn-completed.json` 是同一份数据。
#[test]
fn event_frame_carries_the_same_event_as_the_document_fixture() {
    let text = read_fixture("wire-frames.jsonl");
    let line = text.lines().nth(5).expect("第 6 行是 event 帧");
    let Message::Event { event } = Message::decode(line).expect("event 帧应能解码") else {
        panic!("第 6 行不是 event 帧");
    };
    let document: HudEvent =
        serde_json::from_str(&read_fixture("event-turn-completed.json")).expect("事件夹具应能解析");
    assert_eq!(event, document);
}
