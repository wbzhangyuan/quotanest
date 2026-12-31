import { describe, expect, it } from "vitest";
import { monthDays } from "./date-picker";
import { offsetDate } from "./dashboard";
import { calendarDayDetails, defaultCalendarPreferences as defaults, hasOfficialHolidayData, isBigWeek, isRestDay, orderedWeekdays } from "./calendar-display";
describe("可配置日历", () => {
  // 国务院年度通知中的放假范围（含与周末连休）及补班日期，独立核对内置数据。
  const officialYears = [
    { year: 2024, rest: ["01-01/01-01", "02-10/02-17", "04-04/04-06", "05-01/05-05", "06-08/06-10", "09-15/09-17", "10-01/10-07"], work: ["02-04", "02-18", "04-07", "04-28", "05-11", "09-14", "09-29", "10-12"] },
    { year: 2025, rest: ["01-01/01-01", "01-28/02-04", "04-04/04-06", "05-01/05-05", "05-31/06-02", "10-01/10-08"], work: ["01-26", "02-08", "04-27", "09-28", "10-11"] },
    { year: 2026, rest: ["01-01/01-03", "02-15/02-23", "04-04/04-06", "05-01/05-05", "06-19/06-21", "09-25/09-27", "10-01/10-07"], work: ["01-04", "02-14", "02-28", "05-09", "09-20", "10-10"] },
  ];
  it.each(officialYears)("$year 年全年放假和补班与官方通知一致，普通日期不冒充调休", ({ year, rest, work }) => {
    const expected = new Map(work.map(day => [`${year}-${day}`, "班"]));
    for (const range of rest) {
      const [start, end] = range.split("/");
      for (let day = `${year}-${start}`; day <= `${year}-${end}`; day = offsetDate(day, 1)) expected.set(day, "休");
    }
    for (let day = `${year}-01-01`; day <= `${year}-12-31`; day = offsetDate(day, 1)) {
      const info = calendarDayDetails(day, { ...defaults, showOfficialHolidays: true });
      expect(info.workLabel, day).toBe(expected.get(day) ?? "");
      expect(!!info.officialHoliday, day).toBe(expected.has(day));
      if (expected.has(day)) expect(info.officialHoliday).toContain(expected.get(day) === "班" ? "调休补班" : "放假调休");
    }
  });
  it("官方补班与放假优先于所有个人作息，关闭开关后恢复个人规则", () => {
    for (const workSchedule of ["single", "double", "alternating", "custom"] as const) {
      const options = { ...defaults, workSchedule, showWorkdays: true, showOfficialHolidays: true, customRestWeekdays: [0, 1, 2, 3, 4, 5, 6], bigWeekStart: "2026-10-05" };
      expect(calendarDayDetails("2026-10-10", options)).toMatchObject({ workLabel: "班", officialHoliday: "国庆节 · 调休补班" });
      expect(isRestDay("2026-10-10", options)).toBe(false);
      expect(calendarDayDetails("2026-10-01", { ...options, customRestWeekdays: [] }).workLabel).toBe("休");
    }
    expect(calendarDayDetails("2026-10-10", { ...defaults, showWorkdays: true })).toMatchObject({ workLabel: "休", officialHoliday: "" });
    expect(calendarDayDetails("2026-10-01", { ...defaults, showWorkdays: true }).workLabel).toBe("班");
  });
  it("法定调休独立于其他显示开关，未覆盖年份明确留空或沿用个人作息", () => {
    const options = { ...defaults, showOfficialHolidays: true };
    expect(calendarDayDetails("2026-10-01", options)).toMatchObject({ lunar: "", festivals: [], workLabel: "休", officialHoliday: "国庆节 · 放假调休" });
    expect(calendarDayDetails("2026-10-08", options).workLabel).toBe("");
    expect(calendarDayDetails("2026-10-08", { ...options, showWorkdays: true }).workLabel).toBe("班");
    expect(calendarDayDetails("2026-05-10", options).officialHoliday).toBe("");
    expect(hasOfficialHolidayData(2027)).toBe(false);
    expect(hasOfficialHolidayData(2023)).toBe(false);
    expect(calendarDayDetails("2027-10-01", options)).toMatchObject({ workLabel: "", officialHoliday: "" });
    expect(calendarDayDetails("2027-10-01", { ...options, showWorkdays: true })).toMatchObject({ workLabel: "班", officialHoliday: "" });
    expect(calendarDayDetails("2027-10-02", { ...options, showWorkdays: true }).workLabel).toBe("休");
  });
  it("自定义作息每周重复，周末可上班、工作日可休息，且不受显示起始日影响", () => {
    const options = { ...defaults, workSchedule: "custom" as const, customRestWeekdays: [1, 2, 3], showWorkdays: true, weekStart: 4 };
    for (const [day, label] of [["2026-10-05", "休"], ["2026-10-06", "休"], ["2026-10-07", "休"], ["2026-10-08", "班"], ["2026-10-09", "班"], ["2026-10-10", "班"], ["2026-10-11", "班"], ["2026-10-12", "休"]]) {
      expect(calendarDayDetails(day, options).workLabel).toBe(label);
    }
    for (const day of monthDays("2026-10")) {
      expect(isRestDay(day, { ...options, customRestWeekdays: [] })).toBe(false);
      expect(isRestDay(day, { ...options, customRestWeekdays: [0, 1, 2, 3, 4, 5, 6] })).toBe(true);
    }
    expect(calendarDayDetails("2026-10-05", { ...options, showWorkdays: false }).workLabel).toBe("");
    expect(isRestDay("2026-10-05", { ...options, workSchedule: "double" })).toBe(false);
    expect(isRestDay("2026-10-11", { ...options, workSchedule: "single" })).toBe(true);
  });
  it("七种起始日均对齐首列并覆盖所选月份", () => {
    for (let start = 0; start < 7; start++) {
      const days = monthDays("2026-02", start);
      expect(new Date(`${days[0]}T00:00:00Z`).getUTCDay()).toBe(start);
      expect(days).toContain("2026-02-01"); expect(days).toContain("2026-02-28");
      expect(orderedWeekdays(start).map(day => day.value)).toEqual(Array.from({length:7}, (_, i) => (start + i) % 7));
    }
  });
  it("单休、双休及大小周按周一分周，跨年和参考周之前也连续轮换", () => {
    const options = { ...defaults, workSchedule: "alternating" as const, bigWeekStart: "2025-12-31" };
    expect(isBigWeek("2026-01-03", options.bigWeekStart)).toBe(true);
    expect(isRestDay("2026-01-03", options)).toBe(true);
    expect(isRestDay("2026-01-10", options)).toBe(false);
    expect(isRestDay("2025-12-27", options)).toBe(false);
    expect(isRestDay("2025-12-20", options)).toBe(true);
    expect(isRestDay("2026-01-17", { ...options, weekStart: 0 })).toBe(true);
    expect(isRestDay("2026-01-11", options)).toBe(true);
    expect(isRestDay("2026-01-05", options)).toBe(false);
    expect(isRestDay("2026-01-03", { ...defaults, workSchedule: "single" })).toBe(false);
    expect(isRestDay("2026-01-03", defaults)).toBe(true);
  });
  it("春节、除夕、清明和按星期推算的纪念日显示在正确日期", () => {
    const options = { ...defaults, showLunar: true, showFestivals: true };
    expect(calendarDayDetails("2026-02-16", options).festivals).toContain("除夕");
    expect(calendarDayDetails("2026-02-17", options)).toMatchObject({ lunar: "正月", lunarFull: "正月初一", festivals: ["春节"] });
    expect(calendarDayDetails("2026-04-05", options).festivals).toContain("清明节");
    expect(calendarDayDetails("2026-05-04", options).festivals).toContain("青年节");
    expect(calendarDayDetails("2026-05-10", options).festivals).toContain("母亲节");
    expect(calendarDayDetails("2026-06-21", options).festivals).toContain("父亲节");
    expect(calendarDayDetails("2026-05-03", options).festivals).not.toContain("母亲节");
    expect(calendarDayDetails("2025-07-25", options).lunar).toBe("闰六月");
  });
  it("显示开关相互独立，无节日的日期保留空白，不把节日视为休假", () => {
    expect(calendarDayDetails("2026-02-17", defaults)).toEqual({ lunar: "", lunarFull: "", festivals: [], workLabel: "", officialHoliday: "" });
    expect(calendarDayDetails("2026-02-17", { ...defaults, showFestivals: true, showWorkdays: true })).toMatchObject({ lunar: "", festivals: ["春节"], workLabel: "班" });
    expect(calendarDayDetails("2026-10-08", { ...defaults, showFestivals: true }).festivals).toEqual([]);
  });
});
