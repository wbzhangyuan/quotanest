import { calendarParts, calendarDayStart, weekday, effectiveTimeZone, type AppTimeZone } from "./time-zone";

export type UsagePeriod = "day" | "week" | "month" | "year";
export const usagePeriods: { key: UsagePeriod; label: string }[] = [
  { key: "day", label: "日" }, { key: "week", label: "周" },
  { key: "month", label: "月" }, { key: "year", label: "年" },
];

/** 应用时区决定日历界限；日内按实际经过的小时推进。 */
export function usagePlan(period: UsagePeriod, now: Date, timeZone: AppTimeZone = null) {
  const { year, month, day } = calendarParts(now, timeZone);
  const at = (y: number, m: number, d: number) => calendarDayStart(y, m, d, timeZone);
  const start = at(year, month, day);
  let boundaries: Date[];
  let title: string;
  if (period === "day") {
    const end = at(year, month, day + 1);
    boundaries = [];
    for (let t = +start; t < +end; t += 3_600_000) boundaries.push(new Date(t));
    boundaries.push(end);
    title = `今天 · ${month}月${day}日`;
  } else if (period === "week") {
    const monday = day - (weekday(now, timeZone) + 6) % 7;
    boundaries = Array.from({ length: 8 }, (_, i) => at(year, month, monday + i));
    const first = calendarParts(boundaries[0], timeZone), last = calendarParts(boundaries[6], timeZone);
    title = `本周 · ${first.month}/${first.day}–${last.month}/${last.day}`;
  } else if (period === "month") {
    const days = new Date(Date.UTC(year, month, 0)).getUTCDate();
    boundaries = Array.from({ length: days + 1 }, (_, i) => at(year, month, i + 1));
    title = `本月 · ${year}年${month}月`;
  } else {
    boundaries = Array.from({ length: 13 }, (_, i) => at(year, i + 1, 1));
    title = `本年 · ${year}年`;
  }
  // 跳过整日的地区历史规则不能产生重复查询边界。
  boundaries = boundaries.filter((date, i) => i === 0 || +date > +boundaries[i - 1]);
  const dates = boundaries.slice(0, -1);
  return {
    title,
    boundaries: boundaries.map(date => date.toISOString().replace("Z", "000Z")),
    labels: dates.map(date => {
      const p = calendarParts(date, timeZone);
      return period === "day" ? `${String(p.hour).padStart(2, "0")}:${String(p.minute).padStart(2, "0")}`
        : period === "week" ? ["周日", "周一", "周二", "周三", "周四", "周五", "周六"][weekday(date, timeZone)]
        : period === "month" ? `${p.day}` : `${p.month}月`;
    }),
    details: dates.map(date => {
      const p = calendarParts(date, timeZone);
      return period === "day"
        ? date.toLocaleString("zh-CN", { timeZone: effectiveTimeZone(timeZone), month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false })
        : period === "year" ? `${p.year}年${p.month}月` : `${p.month}月${p.day}日`;
    }),
  };
}

const tokenUnits = [[1_000_000_000, "B"], [1_000_000, "M"], [1_000, "K"]] as const;

/**
 * K / M / B 缩写：一位小数、去掉尾零、四舍五入远离零。
 * 与 Rust `compact_tokens` 同一规则，`protocol/fixtures/compact-tokens.json` 两端同表断言。
 */
export function axisTokenLabel(value: number): string {
  for (const [divisor, suffix] of tokenUnits) {
    if (value >= divisor) return `${Math.round((value / divisor) * 10) / 10}${suffix}`;
  }
  return `${value}`;
}

/** 总览固定一位小数，进位时切换单位，极小正值与零用量分开显示。 */
export function formatOverviewTokens(value: number): string {
  if (value === 0) return "0";
  if (value < 50) return "<0.1K";
  // 差半个最小显示刻度时会进位到下一单位，例如 999.95K → 1.0M。
  const [divisor, suffix] = tokenUnits.find(([unit]) => value >= unit - unit / 20_000) ?? tokenUnits[2];
  return `${(Math.round(value / (divisor / 10)) / 10).toFixed(1)}${suffix}`;
}
