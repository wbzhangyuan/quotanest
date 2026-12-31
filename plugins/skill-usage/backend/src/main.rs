//! JSON Lines 1.0 独立后台进程：非阻塞扫描与增量缓存，stdout 仅输出协议消息。
use quotanest_skill_usage::{aggregate::TimeRange, paths::ScanRoots, worker::SkillUsageWorker};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    sync::mpsc,
};
use zyglance_plugin_sdk::{Event, MAX_MESSAGE_BYTES, Request, response};

fn write_response(value: &zyglance_plugin_sdk::Response) -> io::Result<()> {
    let mut out = io::stdout().lock();
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() >= MAX_MESSAGE_BYTES {
        serde_json::to_writer(
            &mut out,
            &response(
                value.id,
                Err("Skill 统计结果超过单条消息大小上限".into()),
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
    let (sender, receiver) = mpsc::sync_channel::<Vec<u8>>(1);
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

    let mut worker: Option<SkillUsageWorker> = None;

    while let Ok(line) = receiver.recv() {
        let request: Request = serde_json::from_slice(&line)?;
        let mut events: Vec<Event> = Vec::new();

        let result: Result<Value, String> = match request.method.as_str() {
            "host.initialize" if worker.is_none() => (|| {
                if request.params["apiVersion"] != "1.0.0" || request.params["dataVersion"] != 1 {
                    return Err("后台协议版本不兼容".into());
                }
                let data_dir = PathBuf::from(
                    request.params["dataDirectory"]
                        .as_str()
                        .ok_or("缺少插件数据目录")?,
                );
                let roots = ScanRoots::from_system();
                worker = Some(SkillUsageWorker::new(roots, data_dir));
                Ok(json!({ "apiVersion": zyglance_plugin_sdk::API_VERSION }))
            })(),
            "host.tick" => {
                if let Some(w) = worker.as_ref()
                    && let Some(event) = w.take_changed_event()
                {
                    events.push(event);
                }
                Ok(Value::Null)
            }
            "host.stop" => {
                if let Some(w) = worker.take() {
                    w.stop();
                }
                Ok(Value::Null)
            }
            "summary" => worker
                .as_ref()
                .ok_or_else(|| "Skill 使用率后台尚未初始化".to_string())
                .and_then(|w| {
                    let range = TimeRange::parse(request.params["range"].as_str())?;
                    let now_ms = chrono::Utc::now().timestamp_millis();
                    serde_json::to_value(w.summary(range, now_ms)).map_err(|e| e.to_string())
                }),
            "refresh" => worker
                .as_ref()
                .ok_or_else(|| "Skill 使用率后台尚未初始化".to_string())
                .and_then(|w| {
                    let force = request.params["force"].as_bool().unwrap_or(false);
                    serde_json::to_value(w.trigger_scan(force)).map_err(|e| e.to_string())
                }),
            "paths" => worker
                .as_ref()
                .ok_or_else(|| "Skill 使用率后台尚未初始化".to_string())
                .and_then(|w| serde_json::to_value(w.paths()).map_err(|e| e.to_string())),
            _ => Err("不支持的 Skill 使用率命令".into()),
        };

        let stop = request.method == "host.stop" && result.is_ok();
        write_response(&response(request.id, result, events))?;
        if stop {
            break;
        }
    }

    if let Some(w) = worker.take() {
        w.stop();
    }
    Ok(())
}
