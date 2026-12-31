import { describe, expect, it } from "vitest";
import cases from "../../../../protocol/fixtures/time-zones.json";
import { dateKey, timeZoneLabel, startOfLocalDay, otherTimeZones } from "./time-zone";
import { dayBounds } from "./dashboard";
import { usagePlan } from "./usage-history";
import { clockLabel, resetLabel, todayTokens } from "./view";

describe("应用时区：与 Rust 共用日界线夹具", () => {
  for (const row of cases) it(`${row.zone} ${row.day}`, () => {
    const now = new Date(row.now);
    expect(dateKey(now, row.zone)).toBe(row.day);
    expect(+startOfLocalDay(now, 0, row.zone)).toBe(Date.parse(row.start));
    expect(dayBounds(row.day, row.zone)).toEqual([Date.parse(row.start), Date.parse(row.end)]);
    const plan = usagePlan("day", now, row.zone);
    expect(Date.parse(plan.boundaries[0])).toBe(Date.parse(row.start));
    expect(Date.parse(plan.boundaries.at(-1)!)).toBe(Date.parse(row.end));
    expect((Date.parse(row.end) - Date.parse(row.start)) / 3600000).toBe(row.hours);
    expect(plan.labels).toHaveLength(Math.ceil(row.hours));
    expect(plan.boundaries.every((v, i, all) => i === 0 || Date.parse(v) > Date.parse(all[i - 1]))).toBe(true);
  });

  it("UTC 时间戳只改变显示和当日归属", () => {
    const now = new Date("2026-09-21T18:00:00Z");
    expect(clockLabel(+now, true, "Asia/Shanghai")).toBe("02:00:00");
    expect(clockLabel(+now, false, "UTC")).toBe("18:00");
    expect(clockLabel(+now, false, "Asia/Kathmandu")).toBe("23:45");
    expect(timeZoneLabel(now, "Asia/Kathmandu")).toBe("UTC+5:45");
    const bucket = { vendor: "codex", model: "test", start: "2026-09-21T15:00:00.000000Z", input: 123, output: 0, cacheRead: 0, cacheWrite: 0 };
    expect(todayTokens([bucket], "codex", now, "UTC")).toBe(123);
    expect(todayTokens([bucket], "codex", now, "Asia/Shanghai")).toBe(0);
  });

  it("重置日期随时区变化，相对倒计时保持一致", () => {
    const now = new Date("2026-09-20T00:00:00Z");
    expect(resetLabel("2026-09-21T18:00:00Z", now, "UTC")).toBe("9月21日重置");
    expect(resetLabel("2026-09-21T18:00:00Z", now, "Asia/Shanghai")).toBe("9月22日重置");
    expect(resetLabel("2026-09-20T01:00:00Z", now, "Asia/Shanghai")).toBe("1 小时后重置");
  });

  it("周月年按所选日历取界限，支持跨年与闰月", () => {
    const now = new Date("2026-12-31T18:00:00Z");
    expect(usagePlan("year", now, "Asia/Shanghai").title).toBe("本年 · 2027年");
    expect(usagePlan("year", now, "UTC").title).toBe("本年 · 2026年");
    expect(usagePlan("week", now, "Asia/Shanghai").boundaries[0]).toBe("2026-12-27T16:00:00.000000Z");
    expect(usagePlan("month", new Date("2024-02-15T12:00:00Z"), "America/New_York").labels).toHaveLength(29);
    const march = usagePlan("month", new Date("2026-03-15T12:00:00Z"), "America/New_York");
    expect(Date.parse(march.boundaries[8]) - Date.parse(march.boundaries[7])).toBe(23 * 3600000);
  });

  it("午夜显示 00，已保存的别名不会从选项中丢失", () => {
    expect(clockLabel("2026-09-21T16:00:00Z", false, "Asia/Shanghai")).toBe("00:00");
    expect(otherTimeZones("US/Eastern")).toContain("US/Eastern");
  });
});
