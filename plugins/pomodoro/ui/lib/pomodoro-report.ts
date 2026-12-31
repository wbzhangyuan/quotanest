import type { PomodoroSnapshot } from "$protocol/PomodoroSnapshot";
import type { PomodoroRecord } from "$protocol/PomodoroRecord";
import { calendarParts, startOfLocalDay, effectiveTimeZone, type AppTimeZone } from "../../../../packages/plugin-sdk/src/time-zone";

export type PomodoroRange = "day" | "week" | "month";
export function durationLabel(ms: number): string {
  const seconds = Math.floor(Math.max(0, ms) / 1000);
  if (!seconds) return "0 分钟";
  const hours = Math.floor(seconds / 3600), minutes = Math.floor(seconds % 3600 / 60), rest = seconds % 60;
  return [hours ? `${hours} 小时` : "", minutes ? `${minutes} 分钟` : "", rest ? `${rest} 秒` : ""].filter(Boolean).join(" ");
}
export function pomodoroReport(snapshot: PomodoroSnapshot, range: PomodoroRange, now: number, timeZone: AppTimeZone) {
  const day = new Date(now);
  const days = range === "day" ? 1 : range === "week" ? 7 : 30;
  const first = +startOfLocalDay(day, 1 - days, timeZone), last = +startOfLocalDay(day, 1, timeZone);
  const boundaries: number[] = [];
  if (range === "day") {
    for (let at = first; at < last; at += 3_600_000) boundaries.push(at);
    boundaries.push(last);
  } else for (let i = 0; i <= days; i++) boundaries.push(+startOfLocalDay(day, 1 - days + i, timeZone));
  const records: PomodoroRecord[] = [...snapshot.records];
  if (snapshot.active) {
    const active = snapshot.active;
    records.push({ phase: active.phase, startedAt: active.startedAt, endedAt: Math.min(active.deadline, Math.max(active.observedAt, now)), completed: now >= active.deadline });
  }
  const buckets = boundaries.slice(0, -1).map((start, i) => {
    const end = boundaries[i + 1];
    const parts = calendarParts(new Date(start), timeZone);
    let focus = 0, rest = 0, completed = 0;
    for (const record of records) {
      const overlap = Math.max(0, Math.min(record.endedAt, end, now) - Math.max(record.startedAt, start));
      if (record.phase === "focus") focus += overlap; else rest += overlap;
      if (record.phase === "focus" && record.completed && record.endedAt <= now && record.endedAt > start && record.endedAt <= end) completed++;
    }
    return { start, focus, rest, completed, label: range === "day" ? `${String(parts.hour).padStart(2, "0")}:00` : `${parts.month}/${parts.day}`,
      detail: new Date(start).toLocaleString("zh-CN", { timeZone: effectiveTimeZone(timeZone), month: "numeric", day: "numeric", hour: range === "day" ? "2-digit" : undefined, minute: range === "day" ? "2-digit" : undefined, hour12: false }) };
  });
  return { buckets, focus: buckets.reduce((sum, b) => sum + b.focus, 0), rest: buckets.reduce((sum, b) => sum + b.rest, 0), completed: buckets.reduce((sum, b) => sum + b.completed, 0) };
}
