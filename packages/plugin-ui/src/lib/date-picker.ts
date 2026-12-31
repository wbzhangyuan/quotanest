import { offsetDate } from "./dashboard";

/** 使用 UTC 进行纯日历运算，避免宿主时区和夏令时改变所选日期。 */
export function monthDays(month: string, weekStart = 1): string[] {
  const first = `${month}-01`;
  const weekday = new Date(`${first}T00:00:00Z`).getUTCDay();
  const start = offsetDate(first, -((weekday - weekStart + 7) % 7));
  return Array.from({ length: 42 }, (_, index) => offsetDate(start, index));
}

/** 翻月保留日号；目标月较短时落在月末。 */
export function shiftMonth(day: string, amount: number): string {
  const [year, month, date] = day.split("-").map(Number);
  const last = new Date(Date.UTC(year, month + amount, 0)).getUTCDate();
  return new Date(Date.UTC(year, month - 1 + amount, Math.min(date, last))).toISOString().slice(0, 10);
}

export function dateAllowed(day: string, min?: string, max?: string): boolean {
  return (!min || day >= min) && (!max || day <= max);
}
