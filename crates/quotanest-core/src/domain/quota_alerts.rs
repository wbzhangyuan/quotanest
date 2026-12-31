//! 额度告警：本次读数处于阈值或以下、且这个周期这把键没宣布过，就告知一次，
//! 产出 `QuotaLow` / `QuotaExhausted` 事件。去重完全靠持久化的已宣布集合，
//! 不依赖上一次读数。
//!
//! 规则出自 docs/05-server-architecture.md 的「额度告警」段：默认阈值 20% 和
//! 0%；同一窗口同一重置周期只发一次，周期以重置时间标识；已宣布键为
//! `quota:<采样 windowId>:<阈值>:<重置时刻的微秒 epoch>`，账号在采样 windowId 里，
//! 所以换账号等于换了一个窗口，告警从零起算。
//!
//! **键里的时刻写成整数，不写格式化字符串**，理由见 [`announced_key`]：
//! 身份标识不该依赖展示格式。
//!
//! 本文件是纯函数：不读时钟、不做 IO，同输入必定同输出。文案也在这里生成，
//! adapter 不产出任何面向用户的文字。

use std::collections::BTreeSet;

use chrono::{DateTime, Datelike, Timelike, Utc};
use quotanest_protocol::{HudEvent, HudEventKind, QuotaWindow};

use super::quota::{is_usage_share_window, sample_window_id};

/// 默认阈值：剩余 20% 提醒一次，剩余 0%（耗尽）再提醒一次。
///
/// 提成常量而不是给 [`quota_alerts`] 一个默认值：算「新宣布的键」与算
/// 「该保留哪些键」必须用同一份阈值，两处各写各的会让 `prune_announced`
/// 把还该留着的键裁掉。
pub const DEFAULT_QUOTA_THRESHOLDS: [f64; 2] = [20.0, 0.0];

/// 账号规则优先于全局阈值；关闭文字预警仍保留耗尽等级。
/// 外层 None 表示没有账号规则，内层 None 表示规则关闭文字预警。
pub fn resolve_warning_thresholds(rule: Option<Option<u8>>, fallback: &[f64]) -> Vec<f64> {
    match rule {
        Some(Some(percent)) => vec![f64::from(percent), 0.0],
        Some(None) => vec![0.0],
        None => fallback.to_vec(),
    }
}

/// 一次额度告警计算的结果：本次要发的事件，以及本次新记入已宣布集合的键。
///
/// 形状与 `turn_events.rs` 的 `TurnEventOutcome` 一致，调用方两边一样处理。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuotaAlertOutcome {
    /// 本次真正要发给客户端的事件；每个窗口最多一条（只发最严重的那个阈值）。
    pub events: Vec<HudEvent>,

    /// 本次处于阈值或以下、因此新记入已宣布集合的键，格式
    /// `quota:<采样 windowId>:<阈值>:<重置时刻的微秒 epoch 或 none>`。
    ///
    /// 即使某个阈值因为「同一次读数里有更严重的阈值」而没有产出事件，它的键也在
    /// 这里——否则下次读数会把它当成未宣布过的阈值再报一遍。调用方应把这些键并入
    /// 自己（由 Store 持久化）的已宣布集合，下次调用时通过 `announced` 传回来。
    ///
    /// 用 [`BTreeSet`]：键本身没有顺序语义，字典序能让结果可复现。
    pub newly_announced: BTreeSet<String>,
}

/// 算出本次读数该发哪些额度告警。
///
/// - `next`：本次读数的窗口列表。
/// - `announced`：已经宣布过的键集合，由 Store 持久化，重启后仍然有效。
/// - `thresholds`：剩余百分比阈值，默认见 [`DEFAULT_QUOTA_THRESHOLDS`]；
///   单位是百分点，不是小数。
///
/// **不看上一次读数**：本次读数处于阈值或以下就是候选，是否真的发全靠
/// `announced` 里有没有这把键。阈值可配置后「上一次读数」在去重上是多余的——
/// 调高阈值时窗口可能已经在新阈值以下却没有「跨过」的边沿，若还要求上一次
/// 读数更高，这种情况本周期永远不告警，颜色却已经变了。
pub fn quota_alerts(
    next: &[QuotaWindow],
    announced: &BTreeSet<String>,
    thresholds: &[f64],
) -> QuotaAlertOutcome {
    let mut events = Vec::<HudEvent>::new();
    let mut newly_announced = BTreeSet::<String>::new();

    for window in next {
        if is_usage_share_window(window) {
            continue;
        }
        let sample_id = sample_id_of(window);

        // 本次处于阈值以下的全部阈值里最低的那个决定事件种类；其中还没宣布过的键
        // 决定要不要发。两者分开算：已宣布的 0 键不能把「剩余 0%」降级成 QuotaLow。
        let mut worst: Option<f64> = None;
        let mut has_new_key = false;
        for &threshold in thresholds {
            if !at_or_below(window, threshold) {
                continue;
            }
            if worst.is_none_or(|current| threshold < current) {
                worst = Some(threshold);
            }

            let key = announced_key(&sample_id, threshold, window.reset_at);
            if announced.contains(&key) {
                continue; // 这个周期已经报过，跳过
            }
            if !newly_announced.insert(key) {
                continue; // 同一批 next 里出现重复窗口时也去重
            }
            has_new_key = true;
        }

        // 没有处于任何阈值以下，或处于阈值以下的都在这个周期报过了：不发。
        let Some(worst) = worst else { continue };
        if !has_new_key {
            continue;
        }

        // 一次读数从 80% 直掉到 0% 会同时跨过 20 和 0：两把键都记下（免得下次再
        // 报一遍 20），但只发最严重的那条，用户不需要连收两条通知。
        events.push(HudEvent {
            // 阈值 0 表示额度真的用完了，语义比「偏低」更重，用不同的事件种类。
            kind: if worst == 0.0 {
                HudEventKind::QuotaExhausted
            } else {
                HudEventKind::QuotaLow
            },
            vendor: window.vendor.clone(),
            at: window.observed_at,
            title: window.label.clone(),
            body: Some(body(window)),
            session_id: None,
        });
    }

    QuotaAlertOutcome {
        events,
        newly_announced,
    }
}

/// 取一个窗口的采样 windowId，与归一化产出的 [`super::quota::QuotaSample::window_id`] 同口径。
fn sample_id_of(window: &QuotaWindow) -> String {
    sample_window_id(&window.id, window.account_key.as_deref())
}

/// 本次读数是否处于 `threshold` 或以下——不看上一次读数，只看这一次。
///
/// 重复通知不靠这个函数挡：同一把键在这个重置周期只发一次，靠调用方传入的
/// 已宣布集合去重（见 [`quota_alerts`]）。
fn at_or_below(window: &QuotaWindow, threshold: f64) -> bool {
    window.remaining_pct <= threshold
}

/// 拼一个窗口在某个阈值上的已宣布键。
///
/// [`quota_alerts`] 只吐出本次处于阈值或以下且未宣布的那些键，而 `Store::prune_announced` 要的是
/// **所有**阈值的键（不然还该留着的键会被裁掉，阈值下次又报一遍）。调用方因此
/// 需要自己拼键——拼法只此一处，别在调用方那边再抄一份。
pub fn quota_announced_key(window: &QuotaWindow, threshold: f64) -> String {
    announced_key(&sample_id_of(window), threshold, window.reset_at)
}

/// 某个窗口在**当前重置周期**内，`announced` 集合里已经宣布过的全部阈值键——
/// 不管眼下配置着哪些阈值。
///
/// 裁剪已宣布集合（`Store::prune_announced` 的 `keep`）该拿这个，而不是按窗口现在
/// 配置的阈值表现算键：阈值配置随时可能被用户改来改去（全局阈值、按厂商/账号的
/// 规则），已经报过的提醒不该因为配置一时换了个值就被裁掉——裁掉的键会让该窗口
/// 在本周期再次告知，所以 `keep` 必须保留本周期已宣布的全部阈值键，不只是当前
/// 配置的阈值。窗口进入下一个重置周期后
/// `reset_at` 变了，键里的周期段跟着变，旧周期的键自然匹配不上，该丢的还是丢得掉。
pub fn quota_announced_keys_for_window<'a>(
    announced: &'a BTreeSet<String>,
    window: &QuotaWindow,
) -> impl Iterator<Item = &'a String> {
    let prefix = format!("quota:{}:", sample_id_of(window));
    let suffix = match window.reset_at {
        None => ":none".to_string(),
        Some(reset_at) => format!(":{}", reset_at.timestamp_micros()),
    };
    announced
        .iter()
        .filter(move |key| key.starts_with(&prefix) && key.ends_with(&suffix))
}

/// 拼已宣布键：`quota:<采样 windowId>:<阈值>:<重置时刻的微秒 epoch 或 none>`。
///
/// 重置时间进键，是因为「同一窗口同一重置周期只发一次」——窗口重置后
/// [`QuotaWindow::reset_at`] 变成下一个时间点，键随之改变，同一个阈值可以再发一次。
/// 读不到重置时间时用 `none` 占位，这种窗口每个阈值一辈子只发一次。
///
/// **这个键会被 Store 持久化，跨重启比对**，所以时刻一律写成
/// [`DateTime::timestamp_micros`] 的十进制整数，**不走任何面向人的格式化**。
///
/// 这一条是规则不是风格：键只需要「同一瞬间给同一个字符串」，而格式化字符串
/// 还额外背着小数位、时区写法、分隔符这些**展示决定**。让键依赖展示格式，
/// 等于把「线上时间怎么打印」变成一条改不动的持久化契约——一旦哪天想调整线上
/// 形状，存档里的旧键就整片认不出来，已发过的告警重发一遍。微秒 epoch 没有这些
/// 自由度：它就是一个数，与 protocol 怎么打印时间完全无关。
///
/// 精度取微秒，与 [`quotanest_protocol::datetime`] 的线上精度上限一致：
/// 同一个 `reset_at` 经序列化往返之后仍然落在同一个键上。
fn announced_key(sample_id: &str, threshold: f64, reset_at: Option<DateTime<Utc>>) -> String {
    let period = match reset_at {
        None => "none".to_string(),
        Some(reset_at) => reset_at.timestamp_micros().to_string(),
    };
    format!("quota:{sample_id}:{}:{period}", format_number(threshold))
}

/// 事件正文：剩余百分比，能读到重置时间时再补一句什么时候重置。
fn body(window: &QuotaWindow) -> String {
    let remaining = format!("剩余 {}%", format_pct(window.remaining_pct));
    match window.reset_at {
        None => remaining,
        Some(reset_at) => format!("{remaining}，{} 重置", format_utc(&reset_at)),
    }
}

/// 把重置时间写成 `2026-09-18 22:00 UTC`：只到分钟，且显式写出时区，
/// 免得客户端把它当本地时间读。
///
/// 逐字段拼而不用 `strftime`：年份不补零，而 `%Y` 会把三位数年份补成四位。
fn format_utc(time: &DateTime<Utc>) -> String {
    format!(
        "{}-{:02}-{:02} {:02}:{:02} UTC",
        time.year(),
        time.month(),
        time.day(),
        time.hour(),
        time.minute()
    )
}

/// 阈值进已宣布键时的写法：整数不带小数点（20 而不是 20.0），非整数原样保留。
///
/// 这个写法必须稳定：同一个阈值每次都得拼出同一个键，所以不做任何舍入。
/// 规则是「有限且等于自身取整 → 按整数写；否则原样 `Display`」——走整数分支
/// 能顺带把 `-0.0` 写成 `0`（`{}` 会写成 `-0`）。非有限值写作 `Infinity` / `NaN`，
/// 这个拼法是键的一部分，别的实现要照着认。现实阈值取不到这几个值，纯属防御。
fn format_number(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    // i64 装不下的整数值退回 Display。
    if value == value.round() && value.abs() < i64::MAX as f64 {
        return (value as i64).to_string();
    }
    format!("{value}")
}

/// 正文里剩余百分比的写法：先舍入到一位小数再交给 [`format_number`]。
///
/// remaining_pct 由 100 − used_percent 得来，浮点残差很常见（12.333333333333336），
/// 给人看的文案只留一位小数；舍入后是整数就不带小数点。只用于展示，不进键。
/// `f64::round` 是「.5 远离零」。
fn format_pct(value: f64) -> String {
    format_number((value * 10.0).round() / 10.0)
}
