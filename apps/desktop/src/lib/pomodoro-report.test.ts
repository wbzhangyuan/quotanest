import { describe, expect, it } from "vitest";
import { pomodoroReport, durationLabel } from "./pomodoro-report";
import type { PomodoroSnapshot } from "$protocol/PomodoroSnapshot";
const empty: PomodoroSnapshot = { phase: "focus", remainingMs: 1500000, active: null, completed: false, records: [] };
const at = (text: string) => +new Date(text);
describe("番茄钟用时统计", () => {
  it("跨午夜按应用时区拆分，完成次数归入结束日期边界", () => {
    const snapshot = { ...empty, records: [{ phase: "focus" as const, startedAt: at("2026-10-06T15:50:00Z"), endedAt: at("2026-10-06T16:15:00Z"), completed: true }] };
    const report = pomodoroReport(snapshot, "week", at("2026-10-07T04:00:00Z"), "Asia/Taipei");
    expect(report.focus).toBe(1500000);
    expect(report.buckets.at(-2)?.focus).toBe(600000);
    expect(report.buckets.at(-1)?.focus).toBe(900000);
    expect(report.buckets.at(-1)?.completed).toBe(1);
    expect(pomodoroReport(snapshot, "day", at("2026-10-07T04:00:00Z"), "Asia/Taipei").focus).toBe(900000);
  });
  it("暂停间隔不累计，休息独立，进行中只计算到现在与截止时间", () => {
    const start = at("2026-10-07T01:00:00Z");
    const snapshot: PomodoroSnapshot = { ...empty, records: [{ phase: "focus", startedAt: start, endedAt: start + 60000, completed: false }, { phase: "break", startedAt: start + 300000, endedAt: start + 360000, completed: true }], active: { phase: "focus", startedAt: start + 600000, deadline: start + 2100000, observedAt: start + 600000 } };
    expect(pomodoroReport(snapshot, "day", start + 660000, "UTC").focus).toBe(120000);
    const report = pomodoroReport(snapshot, "day", start + 3600000, "UTC");
    expect(report.focus).toBe(1560000);
    expect(report.rest).toBe(60000);
    expect(report.completed).toBe(1);
  });
  it("夏令时的日内图按真实小时推进，覆盖 23 与 25 小时", () => {
    expect(pomodoroReport(empty, "day", at("2026-03-08T16:00:00Z"), "America/New_York").buckets).toHaveLength(23);
    expect(pomodoroReport(empty, "day", at("2026-11-01T16:00:00Z"), "America/New_York").buckets).toHaveLength(25);
  });
  it("无数据及未来记录不伪造时长或完成次数", () => {
    const snapshot: PomodoroSnapshot = { ...empty, records: [{ phase: "focus", startedAt: at("2026-10-08T00:00:00Z"), endedAt: at("2026-10-08T00:25:00Z"), completed: true }] };
    const report = pomodoroReport(snapshot, "month", at("2026-10-07T12:00:00Z"), "UTC");
    expect(report.focus).toBe(0); expect(report.completed).toBe(0); expect(report.buckets).toHaveLength(30);
    expect(durationLabel(0)).toBe("0 分钟"); expect(durationLabel(75000)).toBe("1 分钟 15 秒"); expect(durationLabel(3600000)).toBe("1 小时");
  });
});
