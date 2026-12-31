/** 地区时区的日历运算统一入口。null 表示跟随系统；UTC 时间戳保持不变。 */
export type AppTimeZone = string | null;
const formatters = new Map<string, Intl.DateTimeFormat>();
const midnights = new Map<string, number>();

export function effectiveTimeZone(timeZone: AppTimeZone = null): string {
  return timeZone ?? Intl.DateTimeFormat().resolvedOptions().timeZone;
}

export function calendarParts(date: Date, timeZone: AppTimeZone = null) {
  const zone = effectiveTimeZone(timeZone);
  let formatter = formatters.get(zone);
  if (!formatter) {
    formatter = new Intl.DateTimeFormat("en-CA-u-ca-iso8601-nu-latn", {
      timeZone: zone, year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
    });
    formatters.set(zone, formatter);
  }
  const parts = Object.fromEntries(formatter.formatToParts(date).map(p => [p.type, p.value]));
  return { year: +parts.year, month: +parts.month, day: +parts.day,
    hour: +parts.hour, minute: +parts.minute, second: +parts.second };
}

export function dateKey(date: Date, timeZone: AppTimeZone = null): string {
  const p = calendarParts(date, timeZone);
  return `${p.year}-${String(p.month).padStart(2, "0")}-${String(p.day).padStart(2, "0")}`;
}

/** 只用 UTC Date 做日历加减，随后转换成目标时区的实际时刻。month 从 1 开始。 */
export function calendarDayStart(year: number, month: number, day: number, timeZone: AppTimeZone = null): Date {
  const civil = new Date(Date.UTC(year, month - 1, day));
  const target = civil.toISOString().slice(0, 10);
  const zone = effectiveTimeZone(timeZone);
  const key = `${zone}/${target}`;
  const cached = midnights.get(key);
  if (cached !== undefined) return new Date(cached);
  // 查找本地日期开始的最早一秒，兼容重复零点、缺失零点及非整点偏移。
  let lo = civil.getTime() / 1000 - 36 * 3600;
  let hi = civil.getTime() / 1000 + 36 * 3600;
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (dateKey(new Date(mid * 1000), zone) < target) lo = mid + 1;
    else hi = mid;
  }
  if (midnights.size >= 512) midnights.clear();
  midnights.set(key, lo * 1000);
  return new Date(lo * 1000);
}

export function startOfLocalDay(now: Date, dayOffset = 0, timeZone: AppTimeZone = null): Date {
  const p = calendarParts(now, timeZone);
  return calendarDayStart(p.year, p.month, p.day + dayOffset, timeZone);
}

export function weekday(date: Date, timeZone: AppTimeZone = null): number {
  const p = calendarParts(date, timeZone);
  return new Date(Date.UTC(p.year, p.month - 1, p.day)).getUTCDay();
}

export function timeZoneLabel(now: Date, timeZone: AppTimeZone = null): string {
  return new Intl.DateTimeFormat("en", { timeZone: effectiveTimeZone(timeZone), timeZoneName: "shortOffset" })
    .formatToParts(now).find(p => p.type === "timeZoneName")!.value.replace("GMT", "UTC");
}

export const commonTimeZones = [
  { value: "Asia/Shanghai", label: "中国标准时间 · 上海" },
  { value: "Asia/Hong_Kong", label: "香港" },
  { value: "Asia/Tokyo", label: "日本 · 东京" },
  { value: "Asia/Singapore", label: "新加坡" },
  { value: "America/Los_Angeles", label: "美国 · 洛杉矶" },
  { value: "America/New_York", label: "美国 · 纽约" },
  { value: "Europe/London", label: "英国 · 伦敦" },
  { value: "Europe/Paris", label: "法国 · 巴黎" },
  { value: "Australia/Sydney", label: "澳大利亚 · 悉尼" },
  { value: "UTC", label: "协调世界时 · UTC" },
];

export function otherTimeZones(current: AppTimeZone = null): string[] {
  const intl = Intl as typeof Intl & { supportedValuesOf?: (key: string) => string[] };
  const zones = intl.supportedValuesOf?.("timeZone") ?? [];
  return [...new Set([...zones, ...(current ? [current] : [])])]
    .filter(zone => !commonTimeZones.some(option => option.value === zone)).sort();
}
