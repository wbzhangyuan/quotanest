//! JSONL 活动配方的用例。
//!
//! 两条要知道的：`translate` 读不懂就返回空表——一行翻不出来不影响后面的行与偏移；
//! `stat` 只有「返回 `None`」一种失败表达，而 `read_bytes` 是真的会失败，
//! 靠本文件末尾的 [`FailingFileSystem`] 覆盖。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, TimeDelta, TimeZone, Utc};
use quotanest_collector::recipes::{JsonlActivity, TranslateRecord};
use quotanest_core::application::first_round_offset;
use quotanest_core::domain::{Evidence, EvidenceKind};
use quotanest_core::ports::{
    ActivityBatch, ActivityCapability, FileInfo, Platform, PlatformFileSystem, PlatformPaths,
    PortError, PortResult, ProcessRunner, ReadOffset,
};
use quotanest_core::testing::FakePlatform;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

const ROOT: &str = "/logs";
const PATH: &str = "/logs/a.jsonl";

/// 本轮采集的时间。
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 2, 10, 0, 0).single().unwrap()
}

/// 会话窗口，只在首轮清零（[`first_round_offset`]）时用到；采集本身不看它。
fn history() -> TimeDelta {
    TimeDelta::days(30)
}

/// translate 看到的一条记录，抄下来供断言用。
#[derive(Debug, Clone, PartialEq)]
struct SeenRecord {
    path: String,
    line_offset: u64,
    now: DateTime<Utc>,
    json: Map<String, Value>,
}

/// 记下 translate 收到的每一条 record，并把 `t` 字段翻成一条最简单的证据。
///
/// `unreadable` 那个标签模拟「adapter 读不懂这一行」：返回空表，既不记录也不产证据。
#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<SeenRecord>>,
    unreadable: Mutex<Option<String>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn seen(&self) -> Vec<SeenRecord> {
        self.seen.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.seen.lock().unwrap().clear();
    }

    fn set_unreadable(&self, tag: &str) {
        *self.unreadable.lock().unwrap() = Some(tag.to_string());
    }

    fn translate(self: &Arc<Self>) -> TranslateRecord {
        let recorder = self.clone();
        Arc::new(move |record| {
            let tag = record.json.get("t").and_then(Value::as_str);
            if tag.is_some() && tag == recorder.unreadable.lock().unwrap().as_deref() {
                return Vec::new();
            }
            recorder.seen.lock().unwrap().push(SeenRecord {
                path: record.path.clone(),
                line_offset: record.line_offset,
                now: record.now,
                json: record.json.clone(),
            });
            vec![Evidence::new(
                "s1",
                record.now,
                EvidenceKind::ToolActivity {
                    tool: tag.map(str::to_string),
                    message: None,
                },
            )]
        })
    }
}

/// 已存的偏移表，同时充当 `offset_of` 回调的后台。
#[derive(Default)]
struct Offsets {
    stored: Mutex<BTreeMap<String, ReadOffset>>,
    lookups: Mutex<usize>,
}

impl Offsets {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn set(&self, path: &str, offset: ReadOffset) {
        self.stored.lock().unwrap().insert(path.to_string(), offset);
    }

    fn absorb(&self, batch: &ActivityBatch) {
        self.stored.lock().unwrap().extend(
            batch
                .offsets
                .iter()
                .map(|(path, offset)| (path.clone(), offset.clone())),
        );
    }

    fn lookups(&self) -> usize {
        *self.lookups.lock().unwrap()
    }
}

/// 跑一轮采集。
async fn run(activity: &JsonlActivity, offsets: &Arc<Offsets>) -> ActivityBatch {
    let offsets = offsets.clone();
    let lookup = move |path: &str| {
        *offsets.lookups.lock().unwrap() += 1;
        offsets.stored.lock().unwrap().get(path).cloned()
    };
    activity.collect(now(), &lookup).await.unwrap()
}

/// 一轮采集翻出来的工具名，按证据顺序。
fn tools(batch: &ActivityBatch) -> Vec<Option<String>> {
    batch
        .evidence
        .iter()
        .map(|evidence| match &evidence.kind {
            EvidenceKind::ToolActivity { tool, .. } => tool.clone(),
            other => panic!("这份测试只产 ToolActivity，收到 {other:?}"),
        })
        .collect()
}

/// 期望的工具名列表，省掉一堆 `Some(...)`。
fn expected(tools: &[&str]) -> Vec<Option<String>> {
    tools.iter().map(|tool| Some((*tool).to_string())).collect()
}

fn bytes_of(text: &str) -> u64 {
    text.len() as u64
}

/// 造一个只有一个 root、用默认 accepts 的配方。
fn activity_on(platform: Arc<dyn Platform>, recorder: &Arc<Recorder>) -> JsonlActivity {
    JsonlActivity::new(platform, vec![ROOT.to_string()], recorder.translate())
}

fn offset_keys(batch: &ActivityBatch) -> Vec<&str> {
    batch.offsets.keys().map(String::as_str).collect()
}

// ======================================================= 读与偏移

#[tokio::test]
async fn 首读_两行都翻译_行偏移按字节_偏移停在文件末尾() {
    let first = "{\"t\":\"a\"}\n";
    let second = "{\"t\":\"b\"}\n";
    let fake = Arc::new(
        FakePlatform::builder()
            .file(PATH, format!("{first}{second}"))
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(
        seen.iter().map(|r| r.line_offset).collect::<Vec<_>>(),
        [0, bytes_of(first)]
    );
    assert!(seen.iter().all(|r| r.path == PATH));
    assert_eq!(seen[0].json, json!({"t": "a"}).as_object().unwrap().clone());
    assert_eq!(seen[0].now, now());
    assert_eq!(tools(&batch), expected(&["a", "b"]));
    assert!(batch.reset_sources.is_empty());
    let total = bytes_of(&format!("{first}{second}"));
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(total, total, fake.now())
    );
}

#[tokio::test]
async fn 续读_只翻译追加的那一行_行偏移接着上一轮() {
    let first = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, first).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;
    offsets.absorb(&batch);
    assert_eq!(recorder.seen().len(), 1);

    recorder.clear();
    fake.set_now(fake.now() + TimeDelta::minutes(5));
    let appended = format!("{first}{{\"t\":\"b\"}}\n");
    fake.write_as_string(PATH, &appended).await.unwrap();

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].line_offset, bytes_of(first));
    assert_eq!(seen[0].json, json!({"t": "b"}).as_object().unwrap().clone());
    assert_eq!(tools(&batch), expected(&["b"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(&appended));
    assert_eq!(batch.offsets[PATH].modified, Some(fake.now()));
}

#[tokio::test]
async fn 半行留到下一轮_偏移只推进到最后一个换行之后_补完后只翻译一次() {
    let first = "{\"t\":\"a\"}\n";
    let half = format!("{first}{{\"t\":\"b\"");
    let fake = Arc::new(FakePlatform::builder().file(PATH, &half).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert_eq!(tools(&batch), expected(&["a"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(first));
    assert_eq!(batch.offsets[PATH].size, Some(bytes_of(&half)));

    offsets.absorb(&batch);
    recorder.clear();
    fake.set_now(fake.now() + TimeDelta::minutes(5));
    let whole = format!("{first}{{\"t\":\"b\"}}\n");
    fake.write_as_string(PATH, &whole).await.unwrap();

    let second = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(
        seen.iter()
            .map(|r| r.json["t"].as_str().unwrap().to_string())
            .collect::<Vec<_>>(),
        ["b"]
    );
    assert_eq!(seen[0].line_offset, bytes_of(first));
    assert_eq!(tools(&second), expected(&["b"]));
    assert_eq!(second.offsets[PATH].bytes, bytes_of(&whole));
}

#[tokio::test]
async fn 一个换行都没有_不写偏移_免得下一轮把半行文件当成已读完() {
    let fake = Arc::new(FakePlatform::builder().file(PATH, "{\"t\":\"a\"").build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert!(recorder.seen().is_empty());
    assert!(batch.evidence.is_empty());
    assert!(batch.offsets.is_empty());
    assert!(batch.reset_sources.is_empty());
}

// ======================================================= 重写判定

#[tokio::test]
async fn 变小即重写_进_reset_sources_从_0_重读() {
    let text = "{\"t\":\"a\"}\n{\"t\":\"b\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(text) + 40,
            bytes_of(text) + 40,
            fake.now() - TimeDelta::hours(1),
        ),
    );

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert_eq!(batch.reset_sources, [PATH]);
    assert_eq!(
        recorder
            .seen()
            .iter()
            .map(|r| r.line_offset)
            .collect::<Vec<_>>(),
        [0, bytes_of("{\"t\":\"a\"}\n")]
    );
    assert_eq!(tools(&batch), expected(&["a", "b"]));
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(bytes_of(text), bytes_of(text), fake.now())
    );
}

#[tokio::test]
async fn 大小相同但_mtime_变了也是重写_等长覆盖看不出大小变化() {
    let text = "{\"t\":\"x\"}\n{\"t\":\"y\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(text),
            bytes_of(text),
            fake.now() - TimeDelta::hours(1),
        ),
    );

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert_eq!(batch.reset_sources, [PATH]);
    assert_eq!(tools(&batch), expected(&["x", "y"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(text));
    assert_eq!(batch.offsets[PATH].modified, Some(fake.now()));
}

#[tokio::test]
async fn 大小与_mtime_都没变_跳过_不读不写偏移() {
    let text = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(bytes_of(text), bytes_of(text), fake.now()),
    );

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert!(recorder.seen().is_empty());
    assert!(batch.evidence.is_empty());
    assert!(batch.offsets.is_empty());
    assert!(batch.reset_sources.is_empty());
}

#[tokio::test]
async fn 老格式_read_offset_只有_bytes_按_bytes_续读() {
    let first = "{\"t\":\"a\"}\n";
    let fake = Arc::new(
        FakePlatform::builder()
            .file(PATH, format!("{first}{{\"t\":\"b\"}}\n"))
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(PATH, ReadOffset::new(bytes_of(first)));

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].json, json!({"t": "b"}).as_object().unwrap().clone());
    assert_eq!(seen[0].line_offset, bytes_of(first));
    assert_eq!(tools(&batch), expected(&["b"]));
    assert!(batch.reset_sources.is_empty());
}

#[tokio::test]
async fn 老格式_read_offset_且已读到文件尾_跳过_不读不写偏移() {
    let text = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(PATH, ReadOffset::new(bytes_of(text)));

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert!(recorder.seen().is_empty());
    assert!(batch.offsets.is_empty());
}

#[tokio::test]
async fn 重写后的大小落在旧偏移与旧大小之间_也算重写_从_0_重读() {
    // 上一轮读到 '{"t":"a"}\n{"t":"b' 停在半行：偏移 10、大小 17。
    let first_round = "{\"t\":\"a\"}\n{\"t\":\"b";
    // 文件被整体换成 14 字节的新内容：比偏移长、比大小短，只比偏移会漏判。
    let rewritten_text = "{\"t\":\"C\"}\n{\"X\"";
    let fake = Arc::new(FakePlatform::builder().file(PATH, rewritten_text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of("{\"t\":\"a\"}\n"),
            bytes_of(first_round),
            fake.now() - TimeDelta::hours(1),
        ),
    );

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert_eq!(batch.reset_sources, [PATH]);
    assert_eq!(tools(&batch), expected(&["C"]));
    assert_eq!(recorder.seen()[0].line_offset, 0);
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(
            bytes_of("{\"t\":\"C\"}\n"),
            bytes_of(rewritten_text),
            fake.now()
        )
    );
}

#[tokio::test]
async fn 重写成一整个半行_进_reset_sources_偏移记_0() {
    let text = "{\"t\":\"z\"}";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(40, 40, fake.now() - TimeDelta::hours(1)),
    );

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert_eq!(batch.reset_sources, [PATH]);
    assert!(recorder.seen().is_empty());
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(0, bytes_of(text), fake.now())
    );
}

#[tokio::test]
async fn mtime_同一瞬间但时区表示不同_不算重写() {
    let text = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    // `ReadOffset::modified` 是 `DateTime<Utc>`：换个时区表示再转回来仍是同一个值，
    // 「同一瞬间」这条由类型兜住。
    let east8 = FixedOffset::east_opt(8 * 3600).unwrap();
    let same_moment = fake.now().with_timezone(&east8).with_timezone(&Utc);
    offsets.set(
        PATH,
        ReadOffset::with_stat(bytes_of(text), bytes_of(text), same_moment),
    );

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert!(batch.reset_sources.is_empty());
    assert!(recorder.seen().is_empty());
    assert!(batch.offsets.is_empty());
}

// ======================================================= 文件身份

/// 探针：读过的文件被同路径、更大的新文件换掉（身份变了）→ 重写：进 `reset_sources`、
/// 从 0 读，交出的是新文件的证据，新偏移记新身份。只看大小与 mtime 会从旧偏移续读新文件。
#[tokio::test]
async fn 同路径换成更大的新文件_身份变了_按重写从_0_读() {
    let old = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, old).build());
    fake.set_identity(PATH, 1);
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let activity = activity_on(fake.clone(), &recorder);
    let first = run(&activity, &offsets).await;
    offsets.absorb(&first);
    recorder.clear();

    let new = "{\"t\":\"X\"}\n{\"t\":\"Y\"}\n";
    fake.replace_file(PATH, new, 2);
    let batch = run(&activity, &offsets).await;

    assert_eq!(batch.reset_sources, [PATH]);
    assert_eq!(tools(&batch), expected(&["X", "Y"]));
    assert_eq!(recorder.seen()[0].line_offset, 0);
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(bytes_of(new), bytes_of(new), fake.now()).with_identity(Some(2))
    );
    assert_eq!(first.offsets[PATH].identity, Some(1), "游标记下读时的身份");
}

/// 反例：旧游标（v2 存档迁移来的行）没有身份，本次 stat 有——不算换了文件，照常续读，
/// 新偏移补上身份。否则升级后每个已追踪文件都会被撤回重读一遍。
#[tokio::test]
async fn 旧游标没有身份_不算换了文件_照常续读并补上身份() {
    let first = "{\"t\":\"a\"}\n";
    let whole = format!("{first}{{\"t\":\"b\"}}\n");
    let fake = Arc::new(FakePlatform::builder().file(PATH, &whole).build());
    fake.set_identity(PATH, 7);
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(first),
            bytes_of(first),
            fake.now() - TimeDelta::hours(1),
        ),
    );

    let batch = run(&activity_on(fake.clone(), &recorder), &offsets).await;

    assert!(batch.reset_sources.is_empty());
    assert_eq!(tools(&batch), expected(&["b"]));
    assert_eq!(batch.offsets[PATH].identity, Some(7));
}

// ======================================================= 首轮重读与前缀

/// B1 跨层：首轮 [`first_round_offset`] 把没变文件的已读字节清零后，配方要真的从 0 重读。
/// 只比大小与 mtime 会把它当成没变跳过，首轮就重建不了没变文件的状态机。
#[tokio::test]
async fn 首轮清零后没变的文件照样从_0_重读_证据与第一次相同() {
    let text = "{\"t\":\"a\"}\n{\"t\":\"b\"}\n";
    let fake = Arc::new(FakePlatform::builder().now(now()).file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let activity = activity_on(fake, &recorder);
    let first = run(&activity, &offsets).await;
    offsets.absorb(&first);

    let stored = offsets.clone();
    let lookup = move |path: &str| {
        let offset = stored.stored.lock().unwrap().get(path).cloned();
        first_round_offset(offset, now(), history())
    };
    let second = activity.collect(now(), &lookup).await.unwrap();

    assert!(!second.evidence.is_empty(), "没变的文件被当成已读完跳过了");
    assert_eq!(second.evidence, first.evidence);
    assert_eq!(second.offsets, first.offsets);
    assert!(second.reset_sources.is_empty());
}

/// R2 退为兜底：`load_state` 不收游标里的状态且起始偏移 > 0 → 从 0 翻整个文件给翻译器重建状态，
/// 只交出起始偏移之后的证据；新偏移照常按最后一个换行算，`save_state` 交回的状态进新游标。
#[tokio::test]
async fn 状态恢复不了时从_0_翻译_只交出起始偏移之后的证据() {
    let line_a = "{\"t\":\"a\"}\n";
    let prefix = format!("{line_a}{{\"t\":\"b\"}}\n");
    let whole = format!("{prefix}{{\"t\":\"c\"}}\n{{\"t\":\"d\"}}\n");
    let fake = Arc::new(FakePlatform::builder().file(PATH, &whole).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(&prefix),
            bytes_of(&prefix),
            fake.now() - TimeDelta::hours(1),
        )
        .with_state(Some("stale".to_string())),
    );
    let asked = Arc::new(Mutex::new(Vec::new()));
    let activity = activity_on(fake.clone(), &recorder).with_state_hooks(
        {
            let asked = asked.clone();
            Arc::new(move |path: &str, state: Option<&str>| {
                asked
                    .lock()
                    .unwrap()
                    .push((path.to_string(), state.map(str::to_string)));
                false
            })
        },
        Arc::new(|_: &str| Some("rebuilt".to_string())),
    );

    let batch = run(&activity, &offsets).await;

    assert_eq!(
        recorder
            .seen()
            .iter()
            .map(|r| r.line_offset)
            .collect::<Vec<_>>(),
        [
            0,
            bytes_of(line_a),
            bytes_of(&prefix),
            bytes_of(&prefix) + bytes_of(line_a)
        ],
        "前缀也翻译过，翻译器才重建得了状态"
    );
    assert_eq!(tools(&batch), expected(&["c", "d"]), "前缀的证据丢弃");
    assert!(batch.reset_sources.is_empty());
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(bytes_of(&whole), bytes_of(&whole), fake.now())
            .with_state(Some("rebuilt".to_string()))
    );
    assert_eq!(
        asked.lock().unwrap().as_slice(),
        [(PATH.to_string(), Some("stale".to_string()))]
    );
}

/// 状态钩子：续读时 `load_state` 拿到游标里的状态，就绪就只翻起始偏移之后的行；
/// 起始偏移为 0（这里是首轮清零）时拿到空，让翻译器复位。`save_state` 的返回值进新游标。
#[tokio::test]
async fn 状态钩子_续读交出游标里的状态_起始偏移为_0_时交空() {
    let line_a = "{\"t\":\"a\"}\n";
    let whole = format!("{line_a}{{\"t\":\"b\"}}\n");
    let fake = Arc::new(
        FakePlatform::builder()
            .now(now())
            .file(PATH, &whole)
            .build(),
    );
    let recorder = Recorder::new();
    let loads = Arc::new(Mutex::new(Vec::new()));
    let activity = activity_on(fake.clone(), &recorder).with_state_hooks(
        {
            let loads = loads.clone();
            Arc::new(move |path: &str, state: Option<&str>| {
                loads
                    .lock()
                    .unwrap()
                    .push((path.to_string(), state.map(str::to_string)));
                true
            })
        },
        Arc::new(|_: &str| Some("new".to_string())),
    );
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(line_a),
            bytes_of(line_a),
            fake.now() - TimeDelta::hours(1),
        )
        .with_state(Some("old".to_string())),
    );

    let resumed = run(&activity, &offsets).await;
    assert_eq!(tools(&resumed), expected(&["b"]), "就绪就只翻续读的部分");
    assert_eq!(resumed.offsets[PATH].state.as_deref(), Some("new"));

    let stored = offsets.stored.lock().unwrap().get(PATH).cloned();
    let cleared = move |_: &str| first_round_offset(stored.clone(), now(), history());
    let reread = activity.collect(now(), &cleared).await.unwrap();
    assert_eq!(tools(&reread), expected(&["a", "b"]));

    assert_eq!(
        loads.lock().unwrap().as_slice(),
        [
            (PATH.to_string(), Some("old".to_string())),
            (PATH.to_string(), None)
        ]
    );
}

/// R2 的边：本轮只多了半行，前缀照样重翻（状态照样重建），不交出任何证据，
/// 偏移停在原处不倒退。
#[tokio::test]
async fn 状态恢复不了但尾部只有半行_不交证据_偏移不倒退() {
    let prefix = "{\"t\":\"a\"}\n";
    let whole = format!("{prefix}{{\"t\":\"b\"");
    let fake = Arc::new(FakePlatform::builder().file(PATH, &whole).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    offsets.set(
        PATH,
        ReadOffset::with_stat(
            bytes_of(prefix),
            bytes_of(prefix),
            fake.now() - TimeDelta::hours(1),
        ),
    );
    let activity = activity_on(fake.clone(), &recorder).with_state_hooks(
        Arc::new(|_: &str, _: Option<&str>| false),
        Arc::new(|_: &str| None),
    );

    let batch = run(&activity, &offsets).await;

    assert_eq!(recorder.seen().len(), 1, "前缀那一行翻译过");
    assert!(batch.evidence.is_empty());
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(prefix));
    assert!(batch.reset_sources.is_empty());
}

// ======================================================= 行的取舍

/// R0：采集不按 mtime 挑文件，再老的日志也读、也写偏移；`history` 只管展示。
#[tokio::test]
async fn mtime_再老的文件也照读_照写偏移() {
    let text = "{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let old = now() - TimeDelta::days(90);
    fake.set_modified(PATH, old);
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert_eq!(tools(&batch), expected(&["a"]));
    assert_eq!(
        batch.offsets[PATH],
        ReadOffset::with_stat(bytes_of(text), bytes_of(text), old)
    );
}

#[tokio::test]
async fn 坏行跳过_非_json_与_json_数组都不进_translate_偏移照样越过它们() {
    let text = "not json\n[1,2]\n{\"t\":\"a\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].json, json!({"t": "a"}).as_object().unwrap().clone());
    assert_eq!(seen[0].line_offset, bytes_of("not json\n[1,2]\n"));
    assert_eq!(tools(&batch), expected(&["a"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(text));
}

#[tokio::test]
async fn translate_读不懂某一行就返回空表_只丢那一行_后面的行照常() {
    // translate 读不懂这一行，返回空表。
    let text = "{\"t\":\"bad\"}\n{\"t\":\"good\"}\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    recorder.set_unreadable("bad");
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    let seen = recorder.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].json,
        json!({"t": "good"}).as_object().unwrap().clone()
    );
    assert_eq!(tools(&batch), expected(&["good"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(text));
}

#[tokio::test]
async fn 多字节_utf8_行偏移与新偏移按字节算_不按字符() {
    let first = "{\"t\":\"你好世界\"}\n";
    let second = "{\"t\":\"b\"}\n";
    let whole = format!("{first}{second}");
    let fake = Arc::new(FakePlatform::builder().file(PATH, &whole).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    // 确认这一行确实是多字节：字节数大于字符数。
    assert!(bytes_of(first) > first.chars().count() as u64);
    assert_eq!(
        recorder
            .seen()
            .iter()
            .map(|r| r.line_offset)
            .collect::<Vec<_>>(),
        [0, bytes_of(first)]
    );
    assert_eq!(
        recorder.seen()[0].json,
        json!({"t": "你好世界"}).as_object().unwrap().clone()
    );
    assert_eq!(tools(&batch), expected(&["你好世界", "b"]));
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(&whole));
}

#[tokio::test]
async fn crlf_与空行_行尾回车去掉_空行跳过_偏移含全部字节() {
    let text = "{\"t\":\"a\"}\r\n\r\n{\"t\":\"b\"}\r\n";
    let fake = Arc::new(FakePlatform::builder().file(PATH, text).build());
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert_eq!(tools(&batch), expected(&["a", "b"]));
    assert_eq!(
        recorder
            .seen()
            .iter()
            .map(|r| r.line_offset)
            .collect::<Vec<_>>(),
        [0, bytes_of("{\"t\":\"a\"}\r\n\r\n")]
    );
    assert_eq!(batch.offsets[PATH].bytes, bytes_of(text));
}

// ======================================================= 根目录与文件筛选

#[tokio::test]
async fn accepts_默认只收_jsonl_自定义_accepts_生效() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file(PATH, "{\"t\":\"a\"}\n")
            .file("/logs/b.log", "{\"t\":\"b\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let by_default = run(&activity_on(fake.clone(), &recorder), &offsets).await;
    assert_eq!(tools(&by_default), expected(&["a"]));
    assert_eq!(offset_keys(&by_default), [PATH]);

    recorder.clear();
    let custom =
        activity_on(fake, &recorder).with_accepts(Arc::new(|path: &str| path.ends_with(".log")));
    let custom = run(&custom, &offsets).await;

    assert_eq!(tools(&custom), expected(&["b"]));
    assert_eq!(offset_keys(&custom), ["/logs/b.log"]);
}

#[tokio::test]
async fn root_不存在_跳过_不报错() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file(PATH, "{\"t\":\"a\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let activity = JsonlActivity::new(
        fake,
        vec!["/nope".to_string(), ROOT.to_string()],
        recorder.translate(),
    );

    let batch = run(&activity, &offsets).await;

    assert_eq!(tools(&batch), expected(&["a"]));
}

#[tokio::test]
async fn root_是文件_list_失败_跳过该_root_别的_root_照常() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file(PATH, "{\"t\":\"a\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    // 拿一个文件当 root：exists 为真、list 返回 Err，走的是跳过那条分支。
    let activity = JsonlActivity::new(
        fake,
        vec![PATH.to_string(), ROOT.to_string()],
        recorder.translate(),
    );

    let batch = run(&activity, &offsets).await;

    assert_eq!(tools(&batch), expected(&["a"]));
    assert_eq!(offset_keys(&batch), [PATH]);
}

#[tokio::test]
async fn 多个文件按路径排序_证据顺序稳定() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/z.jsonl", "{\"t\":\"z\"}\n")
            .file("/logs/a.jsonl", "{\"t\":\"a\"}\n")
            .file("/logs/m.jsonl", "{\"t\":\"m\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert_eq!(tools(&batch), expected(&["a", "m", "z"]));
    assert_eq!(
        recorder
            .seen()
            .iter()
            .map(|r| r.path.clone())
            .collect::<Vec<_>>(),
        ["/logs/a.jsonl", "/logs/m.jsonl", "/logs/z.jsonl"]
    );
    assert_eq!(batch.offsets.len(), 3);
}

#[tokio::test]
async fn 两个_root_嵌套_同一个文件只读一次() {
    let nested = "/logs/sub/c.jsonl";
    let fake = Arc::new(
        FakePlatform::builder()
            .file(nested, "{\"t\":\"c\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let activity = JsonlActivity::new(
        fake,
        vec![ROOT.to_string(), "/logs/sub".to_string()],
        recorder.translate(),
    );

    let batch = run(&activity, &offsets).await;

    assert_eq!(tools(&batch), expected(&["c"]));
    assert_eq!(offsets.lookups(), 1);
    assert_eq!(offset_keys(&batch), [nested]);
}

#[tokio::test]
async fn watched_directories_等于_roots() {
    // `&[String]` 借用本身就改不了，而且 roots 是 move 进来的，
    // 调用方手上那份不再存在。
    let fake = Arc::new(FakePlatform::new());
    let recorder = Recorder::new();
    let roots = vec![ROOT.to_string()];
    let activity = JsonlActivity::new(fake, roots, recorder.translate());

    assert_eq!(activity.watched_directories(), [ROOT.to_string()]);
}

// ======================================================= 读失败

#[tokio::test]
async fn read_bytes_失败_只跳过那个文件_不写偏移() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/a.jsonl", "{\"t\":\"a\"}\n")
            .file("/logs/b.jsonl", "{\"t\":\"b\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let platform: Arc<dyn Platform> = Arc::new(FailingPlatform::new(
        fake,
        BTreeSet::new(),
        ["/logs/a.jsonl".to_string()].into(),
    ));
    let activity = JsonlActivity::new(platform, vec![ROOT.to_string()], recorder.translate());

    let batch = run(&activity, &offsets).await;

    assert_eq!(tools(&batch), expected(&["b"]));
    assert_eq!(offset_keys(&batch), ["/logs/b.jsonl"]);
    assert!(batch.reset_sources.is_empty());
}

#[tokio::test]
async fn stat_读不到_只跳过那个文件_不写偏移() {
    // 端口只有「返回 None」这一种表达：读不到就跳过。
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/a.jsonl", "{\"t\":\"a\"}\n")
            .file("/logs/b.jsonl", "{\"t\":\"b\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();
    let platform: Arc<dyn Platform> = Arc::new(FailingPlatform::new(
        fake,
        ["/logs/a.jsonl".to_string()].into(),
        BTreeSet::new(),
    ));
    let activity = JsonlActivity::new(platform, vec![ROOT.to_string()], recorder.translate());

    let batch = run(&activity, &offsets).await;

    assert_eq!(tools(&batch), expected(&["b"]));
    assert_eq!(offset_keys(&batch), ["/logs/b.jsonl"]);
}

#[tokio::test]
async fn 目录本身被列出来时跳过_不当作日志读() {
    // `isDirectory` 那条早退分支。
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/a.jsonl", "{\"t\":\"a\"}\n")
            .directory("/logs/weird.jsonl")
            .build(),
    );
    let recorder = Recorder::new();
    let offsets = Offsets::new();

    let batch = run(&activity_on(fake, &recorder), &offsets).await;

    assert_eq!(tools(&batch), expected(&["a"]));
    assert_eq!(offset_keys(&batch), ["/logs/a.jsonl"]);
}

// ======================================================= 局部失败的文件系统

/// 对指定路径的 `stat` 返回 `None`、`read_bytes` 返回 `Err`，其余全部委托给假平台。
/// `FakePlatform` 自己从不失败，这两条跳过分支只能靠它覆盖。
struct FailingFileSystem {
    inner: Arc<FakePlatform>,
    stat_missing: BTreeSet<String>,
    read_fails: BTreeSet<String>,
}

#[async_trait]
impl PlatformFileSystem for FailingFileSystem {
    async fn exists(&self, path: &str) -> bool {
        self.inner.exists(path).await
    }

    async fn stat(&self, path: &str) -> Option<FileInfo> {
        if self.stat_missing.contains(path) {
            return None;
        }
        self.inner.stat(path).await
    }

    async fn read_as_string(&self, path: &str) -> PortResult<String> {
        self.inner.read_as_string(path).await
    }

    async fn read_bytes(&self, path: &str, start: u64) -> PortResult<Vec<u8>> {
        if self.read_fails.contains(path) {
            return Err(PortError::new("ReadFailed"));
        }
        self.inner.read_bytes(path, start).await
    }

    async fn list(&self, directory: &str, recursive: bool) -> PortResult<Vec<String>> {
        self.inner.list(directory, recursive).await
    }

    async fn list_directories(&self, directory: &str) -> PortResult<Vec<String>> {
        self.inner.list_directories(directory).await
    }

    async fn write_as_string(&self, path: &str, contents: &str) -> PortResult<()> {
        self.inner.write_as_string(path, contents).await
    }

    fn watch(&self, directory: &str) -> PortResult<mpsc::Receiver<String>> {
        self.inner.watch(directory)
    }
}

/// 只把 `fs()` 换成 [`FailingFileSystem`]，其余照旧走假平台。
struct FailingPlatform {
    inner: Arc<FakePlatform>,
    fs: FailingFileSystem,
}

impl FailingPlatform {
    fn new(
        inner: Arc<FakePlatform>,
        stat_missing: BTreeSet<String>,
        read_fails: BTreeSet<String>,
    ) -> Self {
        Self {
            inner: inner.clone(),
            fs: FailingFileSystem {
                inner,
                stat_missing,
                read_fails,
            },
        }
    }
}

impl Platform for FailingPlatform {
    fn paths(&self) -> &dyn PlatformPaths {
        self.inner.paths()
    }

    fn environment(&self) -> &BTreeMap<String, String> {
        self.inner.environment()
    }

    fn fs(&self) -> &dyn PlatformFileSystem {
        &self.fs
    }

    fn processes(&self) -> &dyn ProcessRunner {
        self.inner.processes()
    }
}

#[tokio::test]
async fn 流式采集按完整文件交付且拒收后不读后续文件() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/a.jsonl", "{\"t\":\"a1\"}\n{\"t\":\"a2\"}\n")
            .file("/logs/b.jsonl", "{\"t\":\"b\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let activity = activity_on(fake.clone(), &recorder);
    let mut files = Vec::new();
    activity
        .collect_stream(now(), &|_| None, &mut |batch| {
            files.push(batch);
            false
        })
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(tools(&files[0]), expected(&["a1", "a2"]));
    assert_eq!(offset_keys(&files[0]), vec!["/logs/a.jsonl"]);
    assert!(
        recorder
            .seen()
            .iter()
            .all(|record| record.path == "/logs/a.jsonl")
    );
    assert_eq!(fake.bytes_read(), files[0].offsets["/logs/a.jsonl"].bytes);
}

#[tokio::test]
async fn 流式采集每次只交付一个文件且与整批兼容接口一致() {
    let fake = Arc::new(
        FakePlatform::builder()
            .file("/logs/a.jsonl", "{\"t\":\"a\"}\n")
            .file("/logs/b.jsonl", "{\"t\":\"b\"}\n")
            .build(),
    );
    let recorder = Recorder::new();
    let activity = activity_on(fake, &recorder);
    let whole = activity.collect(now(), &|_| None).await.unwrap();
    let mut merged = ActivityBatch::default();
    let mut count = 0;
    activity
        .collect_stream(now(), &|_| None, &mut |batch| {
            assert_eq!(batch.offsets.len(), 1);
            count += 1;
            merged.evidence.extend(batch.evidence);
            merged.offsets.extend(batch.offsets);
            merged.reset_sources.extend(batch.reset_sources);
            true
        })
        .await
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(merged, whole);
}
