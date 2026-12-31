import type { CalendarEvent } from "$protocol/CalendarEvent";
import { calendarDayStart, type AppTimeZone } from "./time-zone";
import { offsetDate } from "./dashboard";

export function civilStart(day: string, timeZone: AppTimeZone): number {
  const [year, month, date] = day.split("-").map(Number);
  return calendarDayStart(year, month, date, timeZone).getTime();
}

/** 全天事件按原生日历的日期，定时事件按应用时区的实际区间；结束边界不重算次日。 */
export function eventsOnDay(events: readonly CalendarEvent[], day: string, timeZone: AppTimeZone): CalendarEvent[] {
  const start = civilStart(day, timeZone);
  const end = civilStart(offsetDate(day, 1), timeZone);
  return events.filter(event => event.allDay
    ? event.startDay <= day && day < event.endDay
    : event.start < end && event.end > start)
    .sort((a, b) => Number(b.allDay) - Number(a.allDay) || a.start - b.start);
}

export function calendarRange(days: string[], timeZone: AppTimeZone): [number, number] {
  // 覆盖原生全天事件和应用时区不一致的边缘日，最多 44 个自然日。
  return [civilStart(offsetDate(days[0], -1), timeZone), civilStart(offsetDate(days.at(-1)!, 2), timeZone)];
}

export function accessibleDate(day: string): string {
  const [y, m, d] = day.split("-").map(Number);
  return `${y}年${m}月${d}日`;
}
