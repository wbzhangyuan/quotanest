//! JSON Lines 工作进程。stdin 关闭即保存并退出，计时不依赖任何窗口。
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::mpsc,
    time::Duration,
};
use zyglance_plugin_sdk::{Event, MAX_MESSAGE_BYTES, Request, response};
use zyglance_pomodoro::{PomodoroAction, Timer, persist};

struct Worker {
    timer: Timer,
    path: PathBuf,
    dirty: bool,
}
impl Worker {
    fn change(&mut self, action: Option<PomodoroAction>) -> Result<Value, String> {
        // 状态机只追加历史；保留小型回滚点，避免每秒复制完整历史。
        let before = (
            self.timer.phase,
            self.timer.remaining_ms,
            self.timer.completed,
            self.timer.archive.active.clone(),
            self.timer.archive.records.len(),
        );
        let now = chrono::Utc::now().timestamp_millis();
        match action {
            Some(action) => self.timer.apply(action, now),
            None => self.timer.tick(now),
        }
        if self.timer.archive.active != before.3 || self.timer.archive.records.len() != before.4 {
            if let Err(error) = persist(&self.path, &self.timer.archive) {
                self.timer.phase = before.0;
                self.timer.remaining_ms = before.1;
                self.timer.completed = before.2;
                self.timer.archive.active = before.3;
                self.timer.archive.records.truncate(before.4);
                return Err(error);
            }
            self.dirty = true;
        }
        Ok(
            json!({"phase":self.timer.phase,"remainingMs":self.timer.remaining_ms,
            "completed":self.timer.completed,"active":self.timer.archive.active,
            "records":[],"recordCount":self.timer.archive.records.len()}),
        )
    }
    fn history(&self, params: &Value) -> Result<Value, String> {
        let offset = params["offset"].as_u64().ok_or("历史起点无效")? as usize;
        let limit = params["limit"]
            .as_u64()
            .filter(|n| (1..=1024).contains(n))
            .ok_or("历史分页大小无效")? as usize;
        let total = params["total"].as_u64().ok_or("历史版本无效")? as usize;
        if offset > total || total > self.timer.archive.records.len() {
            return Err("历史已变化，请重新读取".into());
        }
        let end = offset.saturating_add(limit).min(total);
        Ok(json!({"records":&self.timer.archive.records[offset..end],"next":end,"total":total}))
    }
}
fn output(value: &zyglance_plugin_sdk::Response) -> io::Result<()> {
    let mut out = io::stdout().lock();
    let bytes = serde_json::to_vec(value)?;
    // 旧 snapshot 接口过大也只返回业务错误，不能让宿主因超长消息杀死计时器。
    if bytes.len() >= MAX_MESSAGE_BYTES {
        serde_json::to_writer(
            &mut out,
            &response(
                value.id,
                Err("历史过大，请更新番茄钟插件并使用分页读取".into()),
                vec![],
            ),
        )?;
    } else {
        out.write_all(&bytes)?;
    }
    out.write_all(b"\n")?;
    out.flush()
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        loop {
            let mut line = Vec::new();
            let result = input
                .by_ref()
                .take((MAX_MESSAGE_BYTES + 1) as u64)
                .read_until(b'\n', &mut line);
            if !matches!(result, Ok(n) if n > 0 && n <= MAX_MESSAGE_BYTES) {
                break;
            }
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let mut worker: Option<Worker> = None;
    let mut pending_error = None;
    loop {
        let line = match receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(line) => line,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(worker) = worker.as_mut()
                    && let Err(error) = worker.change(None)
                {
                    pending_error = Some(error);
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(worker) = worker.as_mut() {
                    worker.change(Some(PomodoroAction::Reset))?;
                }
                break;
            }
        };
        let request: Request = serde_json::from_slice(&line)?;
        let result = match request.method.as_str() {
            "host.initialize" if worker.is_none() => (|| {
                if request.params["apiVersion"] != "1.0.0" || request.params["dataVersion"] != 1 {
                    return Err("后台协议版本不兼容".into());
                }
                let path = PathBuf::from(
                    request.params["storagePath"]
                        .as_str()
                        .ok_or("缺少存储路径")?,
                );
                let bytes = match std::fs::read(&path) {
                    Ok(bytes) => Some(bytes),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    Err(e) => return Err(e.to_string()),
                };
                let timer = Timer::load(bytes.as_deref())?;
                // 异常恢复产生的新归档在后续计时前先原子落盘。
                if let Some(bytes) = bytes.as_ref() {
                    let old: zyglance_pomodoro::Archive =
                        serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
                    if old != timer.archive {
                        persist(&path, &timer.archive)?;
                    }
                }
                worker = Some(Worker {
                    timer,
                    path,
                    dirty: false,
                });
                Ok(json!({"apiVersion":zyglance_plugin_sdk::API_VERSION}))
            })(),
            "state" | "snapshot" | "host.tick" => worker
                .as_mut()
                .ok_or_else(|| "番茄钟尚未初始化".to_string())
                .and_then(|w| w.change(None)),
            "history" => worker
                .as_ref()
                .ok_or_else(|| "番茄钟尚未初始化".to_string())
                .and_then(|w| w.history(&request.params)),
            "action" => worker
                .as_mut()
                .ok_or_else(|| "番茄钟尚未初始化".to_string())
                .and_then(|w| {
                    let action = serde_json::from_value(request.params["action"].clone())
                        .map_err(|_| "无效计时操作".to_string())?;
                    w.change(Some(action))
                }),
            "host.stop" => worker
                .as_mut()
                .map_or(Ok(Value::Null), |w| w.change(Some(PomodoroAction::Reset))),
            _ => Err("不支持的番茄钟命令".into()),
        };
        let mut events = Vec::new();
        if let Some(error) = pending_error.take() {
            events.push(Event {
                name: "error".into(),
                payload: json!(error),
            });
        }
        if let Ok(snapshot) = &result
            && matches!(
                request.method.as_str(),
                "snapshot" | "host.tick" | "action" | "host.stop"
            )
            && (request.method != "host.tick" || worker.as_ref().is_some_and(|w| w.dirty))
        {
            events.push(Event {
                name: "state".into(),
                payload: snapshot.clone(),
            });
            if let Some(worker) = worker.as_mut() {
                worker.dirty = false;
            }
        }
        let stop = request.method == "host.stop" && result.is_ok();
        let result = if matches!(request.method.as_str(), "host.tick" | "host.stop") {
            result.map(|_| Value::Null)
        } else if request.method == "snapshot"
            || request.method == "action" && request.params["compact"] != true
        {
            result.and_then(|_| {
                serde_json::to_value(
                    worker
                        .as_ref()
                        .expect("成功操作已有计时器")
                        .timer
                        .snapshot(),
                )
                .map_err(|e| e.to_string())
            })
        } else {
            result
        };
        // 旧客户端仍接收小型 snapshot；大历史走新 state/history 接口，不重复广播整份档案。
        if matches!(request.method.as_str(), "snapshot" | "action")
            && request.params["compact"] != true
            && worker
                .as_ref()
                .is_some_and(|w| w.timer.archive.records.len() < MAX_MESSAGE_BYTES / 256)
            && let Ok(snapshot) = &result
        {
            events.push(Event {
                name: "snapshot".into(),
                payload: snapshot.clone(),
            });
        }
        output(&response(request.id, result, events))?;
        if stop {
            break;
        }
    }
    Ok(())
}
