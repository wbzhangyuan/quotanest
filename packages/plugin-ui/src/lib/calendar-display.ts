import { HolidayUtil, Solar } from "lunar-typescript";
import type { CalendarPreferences } from "$protocol/CalendarPreferences";
import { offsetDate } from "./dashboard";

export const weekdays = [
  { value: 1, label: "星期一", short: "一" }, { value: 2, label: "星期二", short: "二" },
  { value: 3, label: "星期三", short: "三" }, { value: 4, label: "星期四", short: "四" },
  { value: 5, label: "星期五", short: "五" }, { value: 6, label: "星期六", short: "六" },
  { value: 0, label: "星期日", short: "日" },
];
export const defaultCalendarPreferences: CalendarPreferences = {
  weekStart: 1, highlightedWeekdays: [], showLunar: false, showFestivals: false,
  showWorkdays: false, showOfficialHolidays: false, workSchedule: "double", customRestWeekdays: [6, 0], bigWeekStart: null,
};
// 仅启用已按国务院年度通知核对的内置数据；新年份须核对后再扩展。
export const officialHolidaySources = {
  2024: "https://jdjc.mof.gov.cn/fgzd/202310/t20231025_3913088.htm",
  2025: "https://big5.www.gov.cn/gate/big5/www.gov.cn/zhengce/zhengceku/202411/content_6986383.htm",
  2026: "https://www.beijing.gov.cn/gate/big5/www.beijing.gov.cn/fuwu/bmfw/sy/jrts/202511/t20251104_4258838.html",
};
export const hasOfficialHolidayData = (year: number) => Object.hasOwn(officialHolidaySources, year);
function officialHolidayFor(day: string) {
  return hasOfficialHolidayData(Number(day.slice(0, 4))) ? HolidayUtil.getHoliday(day) : null;
}
export const weekdayOf = (day: string) => new Date(`${day}T00:00:00Z`).getUTCDay();
export const mondayOf = (day: string) => offsetDate(day, -((weekdayOf(day) + 6) % 7));
export function orderedWeekdays(start: number) {
  return Array.from({ length: 7 }, (_, index) => weekdays.find(day => day.value === (start + index) % 7)!);
}
export function isBigWeek(day: string, anchor: string): boolean {
  const weeks = (Date.parse(`${mondayOf(day)}T00:00:00Z`) - Date.parse(`${mondayOf(anchor)}T00:00:00Z`)) / 604800000;
  return weeks % 2 === 0;
}
export function isRestDay(day: string, options: CalendarPreferences): boolean {
  const official = options.showOfficialHolidays ? officialHolidayFor(day) : null;
  if (official) return !official.isWork();
  const weekday = weekdayOf(day);
  if (options.workSchedule === "custom") return options.customRestWeekdays.includes(weekday);
  if (weekday === 0) return true;
  return weekday === 6 && (options.workSchedule === "double"
    || options.workSchedule === "alternating" && !!options.bigWeekStart && isBigWeek(day, options.bigWeekStart));
}
export function calendarDayDetails(day: string, options: CalendarPreferences) {
  let lunar = "", lunarFull = "";
  let festivals: string[] = [];
  if (options.showLunar || options.showFestivals) {
    const [year, month, date] = day.split("-").map(Number);
    const solar = Solar.fromYmd(year, month, date), dateLunar = solar.getLunar();
    if (options.showLunar) {
      lunarFull = `${dateLunar.getMonthInChinese()}月${dateLunar.getDayInChinese()}`;
      lunar = dateLunar.getDay() === 1 ? `${dateLunar.getMonthInChinese()}月` : dateLunar.getDayInChinese();
    }
    if (options.showFestivals) festivals = [...new Set([
      ...dateLunar.getFestivals(), ...solar.getFestivals(),
      ...(dateLunar.getJieQi() === "清明" ? ["清明节"] : []),
    ])];
  }
  const official = options.showOfficialHolidays ? officialHolidayFor(day) : null;
  const workLabel = official ? (official.isWork() ? "班" : "休")
    : options.showWorkdays ? (isRestDay(day, options) ? "休" : "班") : "";
  const officialHoliday = official ? `${official.getName()} · ${official.isWork() ? "调休补班" : "放假调休"}` : "";
  return { lunar, lunarFull, festivals, workLabel, officialHoliday };
}
