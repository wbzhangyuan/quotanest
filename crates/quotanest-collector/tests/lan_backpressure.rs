//! 将出口源码纳入白盒回归，以便直接验证私有队列和永不可写的发送端。
//! 不给生产 API 增加测试开关，也不在 collector 非平台模块增加 cfg 判断。
use quotanest_collector::outlets::lan::discovery;
use quotanest_collector::store;

#[allow(dead_code)]
mod outlet {
    include!("../src/outlets/lan/outlet.rs");

    mod backpressure_tests {
        use super::*;

        #[tokio::test]
        async fn full_queue_removes_connection_and_signals_cancellation() {
            let outlet = LanOutlet::new();
            outlet.inner.lock().running = true;
            let (id, rx, cancelled) = outlet.inner.add_client().unwrap();
            outlet
                .inner
                .lock()
                .clients
                .get_mut(&id)
                .unwrap()
                .authenticated = true;
            for _ in 0..CLIENT_CAPACITY {
                outlet.inner.broadcast(outlet.inner.lock(), "frame".into());
            }
            assert_eq!(rx.len(), CLIENT_CAPACITY);
            assert_eq!(outlet.connection_count(), 1);
            outlet
                .inner
                .broadcast(outlet.inner.lock(), "overflow".into());
            assert_eq!(outlet.connection_count(), 0);
            assert!(cancelled.await.is_err());
        }

        #[tokio::test(start_paused = true)]
        async fn blocked_sender_has_deadline() {
            let sink = futures_util::sink::unfold((), |(), _message: WsMessage| async {
                std::future::pending::<Result<(), ()>>().await
            });
            tokio::pin!(sink);
            let start = tokio::time::Instant::now();
            assert!(
                send_frame(&mut sink, WsMessage::Text("stalled".into()))
                    .await
                    .is_err()
            );
            assert_eq!(start.elapsed(), SEND_TIMEOUT);
        }

        #[tokio::test]
        async fn stop_cancels_even_when_outgoing_queue_is_full() {
            let outlet = LanOutlet::new();
            outlet.inner.lock().running = true;
            let (id, _rx, cancelled) = outlet.inner.add_client().unwrap();
            for _ in 0..CLIENT_CAPACITY {
                outlet
                    .inner
                    .enqueue(&mut outlet.inner.lock(), id, Outgoing::Text("frame".into()));
            }
            outlet.stop().await.unwrap();
            assert!(cancelled.await.is_err());
            assert!(outlet.inner.add_client().is_none());
        }
    }
}
