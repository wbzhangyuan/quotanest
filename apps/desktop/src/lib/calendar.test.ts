import { describe, expect, it } from "vitest";
import type { CalendarEvent } from "$protocol/CalendarEvent";
import { calendarRange, eventsOnDay } from "./calendar";
import { monthDays } from "./date-picker";

const event = (fields: Partial<CalendarEvent>): CalendarEvent => ({ id: "1", title: "日程", calendar: "个人", location: "", start: 0, end: 0, allDay: false, startDay: "", endDay: "", ...fields });
describe("日历日程区间", () => {
  it("跨午夜日程覆盖两天，结束于午夜的日程不重复到次日", () => {
    const row = event({ start: Date.parse("2026-10-07T15:00:00Z"), end: Date.parse("2026-10-07T17:00:00Z") });
    expect(eventsOnDay([row], "2026-10-07", "Asia/Taipei")).toHaveLength(1);
    expect(eventsOnDay([row], "2026-10-08", "Asia/Taipei")).toHaveLength(1);
    expect(eventsOnDay([{ ...row, end: Date.parse("2026-10-07T16:00:00Z") }], "2026-10-08", "Asia/Taipei")).toHaveLength(0);
  });
  it("全天与跨天事件使用原生日历日期，不因应用时区偏移", () => {
    const row = event({ allDay: true, startDay: "2026-10-07", endDay: "2026-10-09" });
    expect(eventsOnDay([row], "2026-10-07", "America/Los_Angeles")).toHaveLength(1);
    expect(eventsOnDay([row], "2026-10-08", "Asia/Taipei")).toHaveLength(1);
    expect(eventsOnDay([row], "2026-10-09", "Asia/Taipei")).toHaveLength(0);
  });
  it("夏令时结束日的最后一小时保留在当天", () => {
    const row = event({ start: Date.parse("2026-11-02T07:00:00Z"), end: Date.parse("2026-11-02T07:30:00Z") });
    expect(eventsOnDay([row], "2026-11-01", "America/Los_Angeles")).toHaveLength(1);
    const [start, end] = calendarRange(monthDays("2026-11"), "America/Los_Angeles");
    expect(end - start).toBeLessThan(45 * 86400000);
  });
});
