//! 独立番茄钟状态机和历史格式，兼容原有存档。
use serde::{Deserialize, Serialize};
use ts_rs::TS;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum PomodoroPhase {
    Focus,
    Break,
}
impl PomodoroPhase {
    pub fn duration(self) -> i64 {
        match self {
            Self::Focus => 25 * 60_000,
            Self::Break => 5 * 60_000,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum PomodoroAction {
    Start,
    Pause,
    Reset,
    Focus,
    Break,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PomodoroRecord {
    pub phase: PomodoroPhase,
    pub started_at: i64,
    pub ended_at: i64,
    pub completed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PomodoroRun {
    pub phase: PomodoroPhase,
    pub started_at: i64,
    pub deadline: i64,
    pub observed_at: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PomodoroSnapshot {
    pub phase: PomodoroPhase,
    pub remaining_ms: i64,
    pub completed: bool,
    pub active: Option<PomodoroRun>,
    pub records: Vec<PomodoroRecord>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Archive {
    pub records: Vec<PomodoroRecord>,
    pub active: Option<PomodoroRun>,
}
#[derive(Clone)]
pub struct Timer {
    pub archive: Archive,
    pub phase: PomodoroPhase,
    pub remaining_ms: i64,
    pub completed: bool,
}
impl Timer {
    pub fn load(bytes: Option<&[u8]>) -> Result<Self, String> {
        let archive: Archive = match bytes {
            Some(bytes) => serde_json::from_slice(bytes)
                .map_err(|e| format!("番茄钟历史无法读取，原文件已保留：{e}"))?,
            None => Archive::default(),
        };
        if archive.records.iter().any(|r| {
            r.started_at < 0
                || r.ended_at < r.started_at
                || r.ended_at - r.started_at > r.phase.duration()
        }) || archive.active.as_ref().is_some_and(|r| {
            r.started_at < 0
                || r.deadline <= r.started_at
                || r.deadline - r.started_at > r.phase.duration()
                || !(r.started_at..=r.deadline).contains(&r.observed_at)
        }) {
            return Err("番茄钟历史包含无效时间，原文件已保留".into());
        }
        let mut timer = Self {
            archive,
            phase: PomodoroPhase::Focus,
            remaining_ms: PomodoroPhase::Focus.duration(),
            completed: false,
        };
        // 异常退出只保留最近检查点，不把离线时间算作专注；重启不续跑。
        if let Some(active) = timer.archive.active.as_ref() {
            let at = active.observed_at;
            timer.finish(at);
        }
        timer.reset(PomodoroPhase::Focus);
        Ok(timer)
    }
    fn reset(&mut self, phase: PomodoroPhase) {
        self.phase = phase;
        self.remaining_ms = phase.duration();
        self.completed = false;
    }
    fn finish(&mut self, now: i64) {
        if let Some(run) = self.archive.active.take() {
            let end = now.max(run.observed_at).clamp(run.started_at, run.deadline);
            self.remaining_ms = run.deadline - end;
            self.completed = self.remaining_ms == 0;
            if end > run.started_at {
                self.archive.records.push(PomodoroRecord {
                    phase: run.phase,
                    started_at: run.started_at,
                    ended_at: end,
                    completed: self.completed,
                });
            }
        }
    }
    pub fn tick(&mut self, now: i64) {
        if let Some(run) = self.archive.active.as_mut() {
            if now >= run.deadline {
                let deadline = run.deadline;
                self.finish(deadline);
            } else if now - run.observed_at >= 15_000 {
                run.observed_at = now;
            }
        }
    }
    pub fn apply(&mut self, action: PomodoroAction, now: i64) {
        self.tick(now);
        match action {
            PomodoroAction::Start if self.archive.active.is_none() => {
                if self.completed {
                    self.reset(self.phase);
                }
                self.archive.active = Some(PomodoroRun {
                    phase: self.phase,
                    started_at: now,
                    deadline: now + self.remaining_ms,
                    observed_at: now,
                });
            }
            PomodoroAction::Pause => self.finish(now),
            PomodoroAction::Reset | PomodoroAction::Focus | PomodoroAction::Break => {
                self.finish(now);
                self.reset(match action {
                    PomodoroAction::Focus => PomodoroPhase::Focus,
                    PomodoroAction::Break => PomodoroPhase::Break,
                    _ => self.phase,
                });
            }
            _ => {}
        }
    }
    pub fn snapshot(&self) -> PomodoroSnapshot {
        PomodoroSnapshot {
            phase: self.phase,
            remaining_ms: self.remaining_ms,
            completed: self.completed,
            active: self.archive.active.clone(),
            records: self.archive.records.clone(),
        }
    }
}
/// 写失败时不提交内存状态，重试不会重复累计；损坏文件不会被覆盖。
pub fn persist(path: &std::path::Path, archive: &Archive) -> Result<(), String> {
    let bytes = serde_json::to_vec(archive).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(path.parent().ok_or("番茄钟目录无效")?).map_err(|e| e.to_string())?;
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, bytes)
        .and_then(|_| std::fs::rename(&temp, path))
        .map_err(|e| format!("保存番茄钟历史失败：{e}"))
}
