//! UI Automation 查询的后台调度；只传整数布局身份，COM 对象不跨线程。
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
const MAX_CACHE_AGE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutKey {
    pub taskbar: usize,
    pub process_id: u32,
    pub bounds: [i32; 4],
    pub width: i32,
    pub margin: i32,
    pub dpi: u32,
}

#[derive(Clone, Copy)]
struct Query {
    key: LayoutKey,
    generation: u64,
}
struct Completed {
    query: Query,
    region: Option<i32>,
}

pub struct LayoutWorker {
    requests: Option<SyncSender<Query>>,
    results: Receiver<Completed>,
    current: Option<LayoutKey>,
    generation: u64,
    in_flight: bool,
    requested_at: Option<Instant>,
    cached: Option<(Option<i32>, Instant)>,
}

impl LayoutWorker {
    pub fn new(query: impl Fn(LayoutKey) -> Option<i32> + Send + 'static) -> Self {
        let (requests, jobs) = mpsc::sync_channel::<Query>(1);
        let (results, completed) = mpsc::sync_channel(1);
        let started = std::thread::Builder::new()
            .name("quotanest-taskbar-layout".into())
            .spawn(move || {
                while let Ok(job) = jobs.recv() {
                    let result = Completed {
                        query: job,
                        region: query(job.key),
                    };
                    if results.send(result).is_err() {
                        break;
                    }
                }
            })
            .is_ok();
        Self {
            requests: started.then_some(requests),
            results: completed,
            current: None,
            generation: 0,
            in_flight: false,
            requested_at: None,
            cached: None,
        }
    }

    /// 主线程只收已完成结果和投递整数快照，绝不等后台完成。
    pub fn poll(&mut self, key: LayoutKey) -> Option<i32> {
        self.poll_at(key, Instant::now())
    }

    pub(crate) fn poll_at(&mut self, key: LayoutKey, now: Instant) -> Option<i32> {
        if self.current != Some(key) {
            self.invalidate();
            self.current = Some(key);
        }
        while let Ok(result) = self.results.try_recv() {
            self.in_flight = false;
            if result.query.key == key && result.query.generation == self.generation {
                // 查询自身耗时过长的结果也不展示；采样开始后布局可能早已变化。
                self.cached = self
                    .requested_at
                    .filter(|at| now.duration_since(*at) <= MAX_CACHE_AGE)
                    .map(|at| (result.region, at));
            }
        }
        if !self.in_flight
            && self
                .requested_at
                .is_none_or(|at| now.duration_since(at) >= REFRESH_INTERVAL)
            && let Some(requests) = &self.requests
        {
            let query = Query {
                key,
                generation: self.generation,
            };
            if requests.try_send(query).is_ok() {
                self.in_flight = true;
                self.requested_at = Some(now);
            }
        }
        self.cached
            .filter(|(_, at)| now.duration_since(*at) <= MAX_CACHE_AGE)
            .and_then(|(region, _)| region)
    }

    /// 保留正在执行的唯一查询，废弃其结果；不能通过重建线程绕过在途上限。
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.current = None;
        self.cached = None;
        self.requested_at = None;
    }
}
