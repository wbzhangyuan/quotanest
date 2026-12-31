//! 控制面命令：采集控制与历史用量查询入口。
//!
//! **命令只做外壳**——取状态、调一次 `Runtime` 的方法、推一次事件。判断一概在 core 里，
//! 这里不缓存、不比较、不补偿。命令全是 `async`：`Runtime` 的四个生命周期方法
//! 各自持着同一把锁，同步命令会把 tauri 的 IPC 线程堵在锁上。
//!
//! 状态没托管时一律返回「尚未就绪」而不是 panic，理由见 `state.rs`。

use std::sync::Arc;
use std::time::Duration;

use quotanest_collector::wiring::CollectorAssembly;
use quotanest_core::domain::usage_histogram::{UsageHistogramQuery, UsageHistoryQuery};
use quotanest_core::ports::Store;
use tauri::{AppHandle, Emitter, Manager};

use crate::types::{
    DesktopReport, UsageHistogramResponse, UsageHistoryResponse, resolve_usage_histogram,
    resolve_usage_history, sanitize_known_revision,
};

use crate::outlet::{EVENT_STATUS, TauriOutlet};
use crate::state::DesktopState;
use crate::types::DesktopStatus;
use crate::windows;

/// 退出时等停机的上限。
///
/// core 的 `stop()` 可能被一轮在途的首轮采集挡住（首轮要拉两家引擎，十几秒起步），
/// 而用户点了「退出」就该退出。超时照样退，代价是最后那一轮的结果不落盘——
/// `SqliteStore` 每个方法一个事务，已经写进去的都提交过了，存档不会因此半截。
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// 状态还没托管时的说辞。前端拿它区分「起不来」和「还在起」。
const NOT_READY: &str = "尚未就绪";

/// 从托管状态里取两个句柄。没托管就是「尚未就绪」。
fn parts(app: &AppHandle) -> Result<(Arc<CollectorAssembly>, Arc<TauriOutlet>), String> {
    let state = app
        .try_state::<DesktopState>()
        .ok_or_else(|| NOT_READY.to_string())?;
    Ok((Arc::clone(&state.assembly), Arc::clone(&state.outlet)))
}

/// 当前状态。没托管时给一份「什么都没起来」的快照，不报错——
/// 弹窗在装配跑完之前也该画得出来。
pub fn snapshot(app: &AppHandle) -> DesktopStatus {
    match parts(app) {
        Ok((assembly, outlet)) => DesktopStatus {
            runtime: assembly.runtime().status().into(),
            server_name: outlet.server_name(),
            sources: assembly
                .runtime()
                .catalog()
                .into_iter()
                .map(crate::types::AgentSourceStatus::from)
                .collect(),
        },
        Err(_) => DesktopStatus::not_started(),
    }
}

/// 推一次 `status` 事件。状态变了就该推，弹窗不必轮询。
pub fn push_status(app: &AppHandle) {
    let _ = app.emit(EVENT_STATUS, snapshot(app));
}

/// 推一次给定的状态。装配失败那条路径用它——那时状态还没托管，
/// [`snapshot`] 只会给出同样的「什么都没起来」，但失败的理由已经打到 stderr 了。
pub fn push_given_status(app: &AppHandle, status: DesktopStatus) {
    let _ = app.emit(EVENT_STATUS, status);
}

/// 运行时快照加主客户端名。纯读内存，弹窗可以随便调。
#[tauri::command]
pub async fn status(app: AppHandle) -> Result<DesktopStatus, String> {
    Ok(snapshot(&app))
}

/// 最近一份报告；还没采集到时是 `null`。
///
/// 与 `report` 事件同一形状：报告加 core 派生的「当前账号窗口」，前端两条路拿到的一样。
#[tauri::command]
pub async fn report_snapshot(app: AppHandle) -> Result<Option<DesktopReport>, String> {
    let (_, outlet) = parts(&app)?;
    Ok(outlet
        .latest_report()
        .map(|report| DesktopReport::from_report(&report)))
}

/// 从完整账本读取历史，范围验证与数值聚合交给 core；不使用 24 小时报告替代历史。
#[tauri::command]
pub async fn usage_histogram(
    app: AppHandle,
    boundaries: Vec<String>,
    vendors: Vec<String>,
    known_revision: Option<String>,
) -> Result<UsageHistogramResponse, String> {
    let boundaries = boundaries
        .iter()
        .map(|value| {
            chrono::DateTime::parse_from_rfc3339(value)
                .map(|at| at.to_utc())
                .map_err(|_| "用量时间格式无效".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let query = UsageHistogramQuery::new(boundaries, vendors)?;
    let known_revision = sanitize_known_revision(known_revision);
    let (assembly, _) = parts(&app)?;
    let store = Arc::clone(assembly.store());
    tauri::async_runtime::spawn_blocking(move || {
        // 读取失败由 SqliteStore 按端口契约 panic，经 JoinError 走下面的错误分支。
        resolve_usage_histogram(known_revision.as_deref(), store.usage_revision(), || {
            query.aggregate(&store.token_buckets_between(query.since(), query.until()))
        })
    })
    .await
    .map_err(|error| format!("历史用量查询失败：{error}"))
}

/// 读取完整账本的四维用量桶，范围验证与过滤由 core 统一处理。
///
/// `known_revision` 是前端上次拿到的存档修订号令牌：与当前一致就只回一个
/// `Unchanged`，不读桶、不序列化（docs/18「历史查询的刷新规则」）。范围校验
/// 不因 `known_revision` 而异——它只影响要不要读桶，不影响读哪段。修订号
/// 必须先于桶读出：并发写入最坏只让这次判断落后一拍、下次再多取一次，
/// 不会因为「先读桶后读修订号」而把已经发生的变化当成没发生。超长的
/// `known_revision` 按未传处理，不报错也不参与比较。
#[tauri::command]
pub async fn usage_history(
    app: AppHandle,
    start: String,
    end: String,
    known_revision: Option<String>,
) -> Result<UsageHistoryResponse, String> {
    let parse = |value: &str| {
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|at| at.to_utc())
            .map_err(|_| "用量时间格式无效".to_string())
    };
    let query = UsageHistoryQuery::new(parse(&start)?, parse(&end)?)?;
    let known_revision = sanitize_known_revision(known_revision);
    let (assembly, _) = parts(&app)?;
    let store = Arc::clone(assembly.store());
    tauri::async_runtime::spawn_blocking(move || {
        let revision = store.usage_revision();
        resolve_usage_history(known_revision.as_deref(), revision, || {
            query.select(store.token_buckets_between(query.since(), query.until()))
        })
    })
    .await
    .map_err(|error| format!("历史用量查询失败：{error}"))
}

/// 只读已去重账本及其来源日志，返回可估速响应的汇总，不传文件路径或正文。
#[tauri::command]
pub async fn usage_speeds(
    app: AppHandle,
    start: String,
    end: String,
) -> Result<Vec<crate::types::UsageSpeedBucket>, String> {
    let parse = |value: &str| {
        chrono::DateTime::parse_from_rfc3339(value)
            .map(|at| at.to_utc())
            .map_err(|_| "用量时间格式无效".to_string())
    };
    let query = UsageHistoryQuery::new(parse(&start)?, parse(&end)?)?;
    let (assembly, _) = parts(&app)?;
    let store = Arc::clone(assembly.store());
    tauri::async_runtime::spawn_blocking(move || {
        static READER: std::sync::OnceLock<
            std::sync::Mutex<quotanest_collector::usage_speed::UsageSpeedReader>,
        > = std::sync::OnceLock::new();
        let events = store.usage_events_between(query.since(), query.until());
        READER
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read(&events)
            .into_iter()
            .map(|b| crate::types::UsageSpeedBucket {
                start: b.start.to_rfc3339(),
                vendor: b.vendor,
                model: b.model,
                output: b.output,
                duration_ms: b.duration_ms,
                samples: b.samples,
            })
            .collect()
    })
    .await
    .map_err(|error| format!("速度读取失败：{error}"))
}

/// 保存用户当前选择的用量表；目标目录与文件名由宿主决定。
#[tauri::command]
pub async fn export_usage_csv(app: AppHandle, csv: String) -> Result<String, String> {
    let directory = app
        .path()
        .download_dir()
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || crate::platform::save_usage_csv(&directory, &csv))
        .await
        .map_err(|error| error.to_string())?
}

/// 按年份与应用时区只读聚合年度 Token 总结，自动去重合并已启用的局域网远端设备账本。
#[tauri::command]
pub async fn usage_annual(
    app: AppHandle,
    year: i32,
    time_zone: Option<String>,
    vendors: Option<Vec<String>>,
    known_revision: Option<String>,
) -> Result<crate::annual_summary::UsageAnnualResponse, String> {
    let (start, end, zone, zone_label) =
        crate::annual_summary::year_bounds_utc(year, time_zone.as_deref())?;
    let known_revision = known_revision.filter(|value| value.len() <= 512);
    let (assembly, _) = parts(&app)?;
    let store = Arc::clone(assembly.store());

    let enabled_peers: Vec<_> = crate::lan_peers::load_stored_peers(&app)
        .unwrap_or_default()
        .into_iter()
        .filter(|peer| peer.enabled)
        .collect();

    let mut join_set = tokio::task::JoinSet::new();
    for (idx, peer) in enabled_peers.into_iter().enumerate() {
        join_set.spawn(async move {
            (
                idx,
                crate::lan_peers::fetch_peer_annual(peer, start, end).await,
            )
        });
    }
    let mut fetched: Vec<(usize, crate::lan_peers::PeerAnnualFetch)> = Vec::new();
    while let Some(res) = join_set.join_next().await {
        if let Ok(item) = res {
            fetched.push(item);
        }
    }
    fetched.sort_by_key(|(idx, _)| *idx);
    let peer_results: Vec<_> = fetched.into_iter().map(|(_, item)| item).collect();

    tauri::async_runtime::spawn_blocking(move || {
        let local_rev = store.usage_revision();
        let combined_revision = if peer_results.is_empty() {
            local_rev
        } else {
            let mut parts = Vec::with_capacity(peer_results.len() + 1);
            parts.push(local_rev);
            for item in &peer_results {
                parts.push(item.revision_part.clone());
            }
            // 用哈希压缩为固定长度令牌，防止多设备时超过 knownRevision 长度上限。
            quotanest_collector::outlets::lan::hash_usage_token(&parts.join("|"))
        };

        crate::annual_summary::resolve_usage_annual(
            known_revision.as_deref(),
            combined_revision,
            || {
                let local_bounds = store.usage_time_bounds();
                let all_bounds = std::iter::once(local_bounds)
                    .chain(peer_results.iter().map(|item| item.bounds));
                let merged_bounds = crate::annual_summary::merge_time_bounds(all_bounds);
                let available_years =
                    crate::annual_summary::available_years_from_bounds(merged_bounds, &zone, year);

                let local_events = store.usage_events_between(start, end);
                let remote_slices: Vec<&[quotanest_collector::outlets::lan::SanitizedUsageEvent]> =
                    peer_results
                        .iter()
                        .map(|item| item.events.as_slice())
                        .collect();
                let merged_events =
                    crate::annual_summary::merge_sanitized_events(&local_events, &remote_slices);

                let remote_merged_count = peer_results
                    .iter()
                    .filter(|item| item.status.status == "online" || item.status.status == "cached")
                    .count();
                let merged_device_count =
                    1_u32.saturating_add(u32::try_from(remote_merged_count).unwrap_or(0));
                let peer_statuses = peer_results.into_iter().map(|item| item.status).collect();

                let mut summary = crate::annual_summary::aggregate_annual_sanitized(
                    year,
                    &zone,
                    zone_label,
                    available_years,
                    &merged_events,
                    vendors.as_deref(),
                    merged_device_count,
                    peer_statuses,
                );
                summary.default_handle = crate::annual_summary::current_os_username();
                summary
            },
        )
    })
    .await
    .map_err(|error| format!("年度用量汇总失败：{error}"))
}

/// 列出已配置的局域网汇总设备（脱敏，不含配对令牌）。
#[tauri::command]
pub async fn lan_peers(app: AppHandle) -> Result<Vec<crate::lan_peers::LanPeerInfo>, String> {
    crate::lan_peers::list_peers(&app)
}

/// 新增或更新局域网汇总设备。
#[tauri::command]
pub async fn save_lan_peer(
    app: AppHandle,
    peer: crate::lan_peers::LanPeerUpsert,
) -> Result<Vec<crate::lan_peers::LanPeerInfo>, String> {
    crate::lan_peers::upsert_peer(&app, peer)
}

/// 删除指定的局域网汇总设备。
#[tauri::command]
pub async fn remove_lan_peer(
    app: AppHandle,
    id: String,
) -> Result<Vec<crate::lan_peers::LanPeerInfo>, String> {
    crate::lan_peers::remove_peer(&app, &id)
}

/// 测试指定局域网设备的连通性与年度同步接口可用性。
#[tauri::command]
pub async fn test_lan_peer(
    app: AppHandle,
    id: String,
    year: Option<i32>,
    time_zone: Option<String>,
) -> Result<crate::lan_peers::LanPeerProbeResult, String> {
    let target = crate::lan_peers::load_stored_peers(&app)?
        .into_iter()
        .find(|peer| peer.id == id)
        .ok_or_else(|| "未找到指定的局域网设备".to_string())?;
    let target_year = year.unwrap_or_else(|| {
        chrono::Utc::now()
            .format("%Y")
            .to_string()
            .parse()
            .unwrap_or(2026)
    });
    let (start, end, _, _) =
        crate::annual_summary::year_bounds_utc(target_year, time_zone.as_deref())?;
    Ok(crate::lan_peers::probe_peer(&target.host, target.port, &target.token, start, end).await)
}

/// 保存年度总结 PNG 卡片图片到系统下载目录；文件名与目录由宿主决定。
#[tauri::command]
pub async fn export_usage_image(
    app: AppHandle,
    png_base64: String,
    year: Option<i32>,
) -> Result<String, String> {
    let directory = app
        .path()
        .download_dir()
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        crate::platform::save_usage_image(&directory, &png_base64, year)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// 立即采集一轮并推送状态。
#[tauri::command]
pub async fn refresh(app: AppHandle) -> Result<(), String> {
    let (assembly, _) = parts(&app)?;
    assembly.runtime().refresh().await;
    push_status(&app);
    let _ = app.emit("plugins-refresh", ());
    Ok(())
}

/// 显示并聚焦主界面窗口。
#[tauri::command]
pub async fn open_main(app: AppHandle) -> Result<(), String> {
    show(&app, windows::MAIN)
}

/// 显示并聚焦设置窗口。
#[tauri::command]
pub async fn open_settings(app: AppHandle) -> Result<(), String> {
    show(&app, windows::SETTINGS)
}

/// 退出：先停采集，再退进程。
///
/// 停机超时也退——见 [`STOP_TIMEOUT`]。状态没托管（装配还没跑完或起不来）时
/// 没有什么可停的，直接退。
#[tauri::command]
pub async fn quit(app: AppHandle) -> Result<(), String> {
    match tokio::time::timeout(STOP_TIMEOUT, crate::plugins::shutdown(&app)).await {
        Ok(Err(error)) => eprintln!("[plugins] {error}"),
        Err(_) => eprintln!("[plugins] 停机超过 {STOP_TIMEOUT:?}，不再等待在途操作"),
        Ok(Ok(())) => {}
    }
    if let Ok((assembly, _)) = parts(&app)
        && tokio::time::timeout(STOP_TIMEOUT, assembly.stop())
            .await
            .is_err()
    {
        eprintln!("[desktop] 停机超过 {STOP_TIMEOUT:?}，不再等，直接退出");
    }
    app.exit(0);
    Ok(())
}

/// 显示并聚焦某个窗口。窗口在 `tauri.conf.json` 里声明过，取不到就是配置坏了。
pub(crate) fn show(app: &AppHandle, label: &str) -> Result<(), String> {
    let window = app
        .get_webview_window(label)
        .ok_or_else(|| format!("没有叫 {label} 的窗口"))?;
    window.show().map_err(|error| error.to_string())?;
    crate::platform::apply_activation_policy(app, true);
    window.unminimize().map_err(|error| error.to_string())?;
    window.set_focus().map_err(|error| error.to_string())?;
    Ok(())
}
