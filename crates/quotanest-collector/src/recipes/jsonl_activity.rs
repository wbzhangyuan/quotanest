//! JSONL 活动配方：把「一行一个 JSON 对象、只追加」的本地日志按字节偏移增量读成证据。
//!
//! 这是 `ActivityCapability` 的通用实现，各家把转录写成 `.jsonl` 的 Agent 共用它。
//! 配方只负责「读哪些文件、从哪个字节读、
//! 哪些行算完整」；一行 JSON 具体是什么意思由 adapter 的 `translate` 回调翻译成
//! [`Evidence`]。
//!
//! 读哪些文件不看时间：`roots` 下每个被 `accepts` 认的文件都算，每轮一次 `stat` 判变动，
//! 没新字节的跳过。有状态的翻译器经两个钩子把每文件的翻译状态放进游标：读前 `load_state`
//! 从游标恢复，读完 `save_state` 交回、随新偏移一起提交；恢复不了时从文件头重翻一遍前缀，
//! 前缀的证据只用来重建状态、不交出去。规则见 docs/20「采集」与 docs/21「游标」。
//!
//! 数据正确性靠两件事：偏移按字节算（不按字符），以及只喂以换行结尾的完整行。
//! 详见 docs/05-server-architecture.md「实现顺序」第 2 步的批次 3 裁定。
//!
//! 三点形状：`translate` 回调返回 `Vec<Evidence>`，翻不出来就是空表，没有失败分支；
//! `fs.stat` 的「读不到」只有 `None` 一种表达，路径出问题与文件不存在合成同一条
//! 跳过分支；配方持整个 `Arc<dyn Platform>`（`fs()` 返回借用，没法单独 `Arc` 化）。

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use quotanest_core::domain::Evidence;
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, ActivitySink, OffsetLookup, Platform, PortResult, ReadOffset,
};
use serde_json::{Map, Value};

/// 换行符 `\n` 的字节值。行的边界一律按它切，不认 `\r` 单独成行。
const LF: u8 = 0x0A;

/// 回车符 `\r` 的字节值。CRLF 结尾的日志里它跟在行尾，交给 `translate` 前去掉。
const CR: u8 = 0x0D;

/// 日志里的一行：解出来的 JSON 对象，加上定位它所需要的上下文。
pub struct JsonlRecord {
    /// 这一行来自哪个文件，绝对路径。`TokensUsed::source` 用它，撤回以文件为单位。
    pub path: String,

    /// 这一行解码出来的 JSON 对象。不是对象（数组、数字、坏 JSON）的行不会走到这里。
    pub json: Map<String, Value>,

    /// 这一行第一个字节在**文件**里的偏移（不是本轮读到的缓冲区里的偏移），单位字节，
    /// 从文件头算起。adapter 用它拼 `n:<行偏移>`、`u:<行偏移>` 这类证据键，所以它必须
    /// 跨多轮增量读取保持稳定、且按字节计算。
    pub line_offset: u64,

    /// 本轮采集的时间，由调用方传入。配方自己不取时钟。
    pub now: DateTime<Utc>,
}

impl fmt::Debug for JsonlRecord {
    /// 只打路径与键名，不打值：日志里的值可能是对话正文。
    ///
    /// 手写而不是 `derive`：`derive(Debug)` 会把整份 JSON 打出来，
    /// 等于从侧门把对话正文漏进日志。
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "JsonlRecord(path: {}, lineOffset: {}, keys: {:?})",
            self.path,
            self.line_offset,
            self.json.keys().collect::<Vec<_>>()
        )
    }
}

/// 把一行 JSON 翻译成零条或多条证据。adapter 读不懂这一行时返回空表。
pub type TranslateRecord = Arc<dyn Fn(&JsonlRecord) -> Vec<Evidence> + Send + Sync>;

/// 决定收哪些文件。
pub type AcceptsPath = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// 读一个文件之前调用：把游标里的翻译状态交给翻译器（起始偏移为 0 时传 `None`，让它复位）。
/// 返回 `true` 表示翻译器已就绪、可以从起始偏移续读；返回 `false` 且起始偏移大于 0 时，
/// 配方从文件头重翻前缀给它重建状态。
pub type LoadState = Arc<dyn Fn(&str, Option<&str>) -> bool + Send + Sync>;

/// 读完一个文件之后调用：翻译器交出读到新偏移为止的状态，配方放进新游标的 `state`。
pub type SaveState = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// 默认只收扩展名 `.jsonl` 的文件。
fn accepts_jsonl(path: &str) -> bool {
    path.ends_with(".jsonl")
}

/// 按偏移增量读 JSONL 日志的 `ActivityCapability`。
///
/// 一轮 [`ActivityCapability::collect`] 做的事：列 `roots` 下的文件 → 按 `accepts`
/// 过滤并按路径排序 → 逐个文件判断「被重写 / 没变 / 续读」→ `load_state` → 只把完整行交给
/// `translate`（状态恢复不了时从文件头翻起，只交出续读部分的证据）→ 把新偏移、读前 `stat`
/// 的大小、mtime、身份与 `save_state` 交回的状态一起放进 `ActivityBatch::offsets`。
///
/// 配方不写 Store，也不决定提交顺序：落地顺序由应用层按 `ActivityBatch` 的约定来。
pub struct JsonlActivity {
    /// 平台句柄，配方只用它的 `fs()`。
    platform: Arc<dyn Platform>,
    /// 要递归扫的目录，同时是「这些目录变了就该再采集一轮」的监视清单。
    roots: Vec<String>,
    accepts: AcceptsPath,
    translate: TranslateRecord,
    load_state: LoadState,
    save_state: SaveState,
}

impl JsonlActivity {
    /// `accepts` 取默认值（只收 `.jsonl`），要换用 [`JsonlActivity::with_accepts`]；
    /// 状态钩子默认是纯函数翻译器的：`load_state` 恒就绪、`save_state` 恒为 `None`，
    /// 要换用 [`JsonlActivity::with_state_hooks`]。
    pub fn new(
        platform: Arc<dyn Platform>,
        roots: Vec<String>,
        translate: TranslateRecord,
    ) -> Self {
        Self {
            platform,
            roots,
            accepts: Arc::new(accepts_jsonl),
            translate,
            load_state: Arc::new(|_, _| true),
            save_state: Arc::new(|_| None),
        }
    }

    /// 换一个「收哪些文件」的判断。
    #[must_use]
    pub fn with_accepts(mut self, accepts: AcceptsPath) -> Self {
        self.accepts = accepts;
        self
    }

    /// 装上有状态翻译器的两个钩子，见 [`LoadState`] 与 [`SaveState`]。
    #[must_use]
    pub fn with_state_hooks(mut self, load_state: LoadState, save_state: SaveState) -> Self {
        self.load_state = load_state;
        self.save_state = save_state;
        self
    }

    /// 读一个文件，把结果追加进三个累加器。任何一步读失败都只跳过这个文件：
    /// 不写 offsets、不进 resetSources，下一轮原样重试。
    async fn collect_file(
        &self,
        path: &str,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        batch: &mut ActivityBatch,
    ) {
        let fs = self.platform.fs();
        // 端口只有「没有」这一种表达：读不到就跳过这个文件。
        let Some(info) = fs.stat(path).await else {
            return;
        };
        if info.is_directory {
            return;
        }

        let prev = offset_of(path);

        // 重写判定，四种表现，任一命中就从 0 重读，并让应用层先撤回这个来源此前的贡献：
        // 1. 存的身份与本次 stat 的都有值且不同 —— 同一路径换了一个文件，哪怕新文件更大。
        //    一边没有身份（老记录、平台给不出）不算：否则升级后每个已追踪文件都被撤回重读；
        // 2. 文件比上次 stat 到的大小还短 —— 被截断或换了一个新文件。比的是大小不是
        //    偏移：上次末尾若是半行，偏移停在换行处、比大小小；新文件的大小落在两者
        //    之间时只比偏移会漏判，从此永远从错的字节续读，还留着不该留的旧事件；
        // 3. 老记录没有 size：只能比已读偏移，比它还短才算；
        // 4. 大小与上次一模一样但 mtime 变了 —— 等长覆盖，字节全换了偏移却看不出来。
        // 已知盲区：没有身份时，等长覆盖发生在 mtime 粒度之内（有的文件系统只有秒级）测不出，
        // 参考实现同样如此。
        let rewritten = prev.as_ref().is_some_and(|prev| {
            prev.identity
                .zip(info.identity)
                .is_some_and(|(stored, current)| stored != current)
                || info.size < prev.bytes
                || prev.size.is_some_and(|size| info.size < size)
                || match (prev.size, prev.modified) {
                    (Some(size), Some(modified)) => info.size == size && info.modified != modified,
                    _ => false,
                }
        });

        let start = if rewritten {
            0
        } else {
            prev.as_ref().map_or(0, |prev| prev.bytes)
        };
        // 没判重写、已读字节 == 大小：一个新字节都没有，连读都省掉。只有这一种跳过——
        // 大小与 mtime 没变但已读字节 < 大小（末尾半行，或首轮把已读字节清零）照常续读。
        if !rewritten && start == info.size {
            return;
        }

        // 翻译器从游标恢复这个文件的状态；起始偏移为 0（新文件、重写、首轮清零）时传空，
        // 让它复位。恢复不了（没有状态、版本不符）就从文件头重翻一遍前缀给它重建，
        // 前缀的证据只喂翻译器，不交出去。
        let stored_state = if start > 0 {
            prev.as_ref().and_then(|prev| prev.state.as_deref())
        } else {
            None
        };
        let ready = (self.load_state)(path, stored_state);
        let read_from = if ready { start } else { 0 };
        let Ok(bytes) = fs.read_bytes(path, read_from).await else {
            return;
        };

        // 只处理到最后一个换行为止：末尾那截没有换行的内容是正在写入的半行，留到下一轮
        // 它补完了再读。偏移因此只推进到最后一个换行之后。
        let Some(last_newline) = bytes.iter().rposition(|byte| *byte == LF) else {
            // 本轮读到的全是半行，偏移推进不了，不写 offsets。
            // 但重写本身必须让调用方知道：撤回不能漏，所以 resetSources 照进，偏移记 0
            // 表示「从头开始，目前一行都没读到」。
            if rewritten {
                batch.reset_sources.push(path.to_string());
                batch.offsets.insert(
                    path.to_string(),
                    ReadOffset::with_stat(0, info.size, info.modified)
                        .with_identity(info.identity)
                        .with_state((self.save_state)(path)),
                );
            }
            return;
        };

        let mut line_start = 0usize;
        for i in 0..=last_newline {
            if bytes[i] != LF {
                continue;
            }
            let mut line_end = i;
            // CRLF 的日志：行尾的 \r 不属于 JSON。
            if line_end > line_start && bytes[line_end - 1] == CR {
                line_end -= 1;
            }
            if line_end > line_start {
                let line_offset = read_from + line_start as u64;
                let record = decode(path, &bytes[line_start..line_end], line_offset, now);
                if let Some(record) = record {
                    let evidence = (self.translate)(&record);
                    if line_offset >= start {
                        batch.evidence.extend(evidence);
                    }
                }
            }
            line_start = i + 1;
        }

        // 新偏移按字节算：最后一个换行的下标 + 1，再加上本轮读的起点。翻译状态与它一同提交：
        // 批次作废时两者一起作废，下一轮从旧游标连同旧状态重来。
        batch.offsets.insert(
            path.to_string(),
            ReadOffset::with_stat(
                read_from + last_newline as u64 + 1,
                // size 与 modified 取读前 stat 的值：stat 之后又被追加的内容这轮读不到也不记，
                // 下一轮它的大小和记下的不一样，自然会被当成有新内容。
                info.size,
                info.modified,
            )
            .with_identity(info.identity)
            .with_state((self.save_state)(path)),
        );
        if rewritten {
            batch.reset_sources.push(path.to_string());
        }
    }

    /// 按调用方给出的候选文件路径增量采集，复用重写判定、状态钩子与偏移提交逻辑。
    /// 路径会先经 `accepts` 过滤、去重并按字典序排序。
    pub async fn collect_paths_stream(
        &self,
        paths: Vec<String>,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        let unique: BTreeSet<String> = paths
            .into_iter()
            .filter(|path| (self.accepts)(path))
            .collect();

        for path in unique {
            let mut batch = ActivityBatch::default();
            self.collect_file(&path, now, offset_of, &mut batch).await;
            // 空批次也交付，让停止/世代检查覆盖没有变动的文件。
            if !emit(batch) {
                return Ok(());
            }
        }

        Ok(())
    }
}

#[async_trait]
impl ActivityCapability for JsonlActivity {
    /// 要扫的根目录，同时是「这些目录变了就该再采集一轮」的监视清单。
    fn watched_directories(&self) -> &[String] {
        &self.roots
    }

    /// 读一轮：从 `offset_of` 给的偏移继续，返回本轮的证据、新偏移与要撤回的来源。
    ///
    /// `now` 是本轮时间。`roots` 下每个被 `accepts` 认的文件都看，不按 mtime 挑；
    /// 没变的文件一次 `stat` 就跳过。这个实现从不失败，永远返回 `Ok`。
    async fn collect(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
    ) -> PortResult<ActivityBatch> {
        let mut batch = ActivityBatch::default();
        self.collect_stream(now, offset_of, &mut |file| {
            batch.evidence.extend(file.evidence);
            batch.offsets.extend(file.offsets);
            batch.reset_sources.extend(file.reset_sources);
            true
        })
        .await?;
        Ok(batch)
    }

    async fn collect_stream(
        &self,
        now: DateTime<Utc>,
        offset_of: OffsetLookup<'_>,
        emit: ActivitySink<'_>,
    ) -> PortResult<()> {
        // 两个 root 嵌套时同一个文件会被列到两次；只处理第一次，否则同一段字节会被
        // 用同一个 prev 偏移读两遍，证据翻倍。
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let fs = self.platform.fs();

        for root in &self.roots {
            if !fs.exists(root).await {
                continue;
            }
            // 列目录失败（权限、目录刚被删）只跳过这个 root，别的 root 照常。
            let Ok(listed) = fs.list(root, true).await else {
                continue;
            };
            // 按路径排序：同一批文件在不同平台、不同文件系统上的返回顺序不定，排序之后
            // 证据顺序才是确定的。
            let mut paths: Vec<String> = listed
                .into_iter()
                .filter(|path| (self.accepts)(path))
                .collect();
            paths.sort();

            for path in paths {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let mut batch = ActivityBatch::default();
                self.collect_file(&path, now, offset_of, &mut batch).await;
                // 空批次也交付，让停止/世代检查覆盖没有变动的文件。
                if !emit(batch) {
                    return Ok(());
                }
            }
        }

        Ok(())
    }
}

/// 把 `bytes` 这一行解成 [`JsonlRecord`]；不是 JSON 对象就返回 `None`。
fn decode(path: &str, bytes: &[u8], line_offset: u64, now: DateTime<Utc>) -> Option<JsonlRecord> {
    // from_utf8_lossy：日志被截断在多字节字符中间时用替换字符顶上，
    // 不让整行解不出来——增量读天然会切在半个字符上。
    let text = String::from_utf8_lossy(bytes);
    let Ok(Value::Object(json)) = serde_json::from_str::<Value>(&text) else {
        return None;
    };
    Some(JsonlRecord {
        path: path.to_string(),
        json,
        line_offset,
        now,
    })
}
