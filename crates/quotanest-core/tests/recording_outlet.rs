//! `RecordingOutlet` 的用例。
//!
//! 它是 Scheduler 与 Runtime 的用例断言「到底发了什么」的唯一手段，
//! 自己没测过的话，那些用例红了都分不清是谁的问题。

use std::sync::Arc;

use chrono::{DateTime, TimeZone, Utc};
use quotanest_core::ports::{Clock, Outlet, OutletContext, OutletStatus};
use quotanest_core::testing::RecordingOutlet;
use quotanest_core::testing::TokioClock;
use quotanest_protocol::messages::{HudEvent, HudEventKind};
use quotanest_protocol::models::UsageReport;

fn day() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 18, 0, 0, 0).unwrap()
}

fn context() -> OutletContext {
    let clock: Arc<dyn Clock> = Arc::new(TokioClock::new(day()));
    OutletContext::new("s1", "n1", "t1", clock)
}

fn event(title: &str) -> HudEvent {
    HudEvent {
        kind: HudEventKind::TurnCompleted,
        vendor: "claude".to_string(),
        at: day(),
        title: title.to_string(),
        body: None,
        session_id: None,
    }
}

/// `id` 由调用方给，与真实出口一样。
#[test]
fn id_is_what_the_caller_gave() {
    assert_eq!(RecordingOutlet::new("lan").id(), "lan");
}

/// `start` 把每次收到的上下文按顺序记下来。
#[tokio::test(start_paused = true)]
async fn start_records_every_context_it_receives() {
    let outlet = RecordingOutlet::new("lan");

    outlet.start(context()).await.unwrap();
    outlet.start(context()).await.unwrap();

    assert_eq!(outlet.started(), vec![context(), context()]);
}

/// `publish` 收的是 `Arc`：同一份报告发给多个出口时不必各自深拷贝。
#[tokio::test(start_paused = true)]
async fn publish_and_emit_record_in_order() {
    let outlet = RecordingOutlet::new("lan");
    let report = Arc::new(UsageReport::empty(day()));

    outlet.publish(report.clone());
    outlet.emit(event("一"));
    outlet.emit(event("二"));

    let published = outlet.published();
    assert_eq!(published.len(), 1);
    assert!(
        Arc::ptr_eq(&published[0], &report),
        "存的是同一个 Arc，没有深拷贝"
    );
    assert_eq!(outlet.emitted(), vec![event("一"), event("二")]);
}

/// `stop` 只数次数。
#[tokio::test(start_paused = true)]
async fn stop_counts_calls() {
    let outlet = RecordingOutlet::new("lan");
    assert_eq!(outlet.stopped(), 0);

    outlet.stop().await.unwrap();
    outlet.stop().await.unwrap();

    assert_eq!(outlet.stopped(), 2);
}

/// `status()` 每调一次就是一次新订阅，只收得到订阅之后推的状态。
#[tokio::test(start_paused = true)]
async fn status_only_delivers_what_is_pushed_after_subscribing() {
    let outlet = RecordingOutlet::new("lan");

    // 还没人订阅时推的这条会被丢掉，不会补发。
    outlet.push_status(OutletStatus::new("lan"));

    let mut status = outlet.status();
    let later = OutletStatus {
        connections: 2,
        ..OutletStatus::new("lan")
    };
    outlet.push_status(later.clone());

    assert_eq!(status.recv().await.unwrap(), later);
}
