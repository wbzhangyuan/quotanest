import type { DashboardItems } from "$protocol/DashboardItems";
import type { TokenBucket } from "$protocol/TokenBucket";
import { calendarDayStart, dateKey, type AppTimeZone } from "../../../packages/plugin-ui/src/lib/time-zone";
import { sourceId } from "../../../packages/plugin-ui/src/lib/dashboard";
import { isDashboardVendorVisible } from "../../../packages/plugin-ui/src/lib/popover-display";
import { sumTokens } from "../../../packages/plugin-ui/src/lib/tokens";

/** 每列从周一到周日；只查询到今天，未来日格保留位置但不表示零用量。 */
export function tokenActivityPlan(today: string, timeZone: AppTimeZone = null) {
  const civil = new Date(`${today}T00:00:00Z`);
  const weekday = (civil.getUTCDay() + 6) % 7;
  const first = new Date(+civil - (84 + weekday) * 86_400_000);
  const cells = Array.from({ length: 91 }, (_, index) => {
    const date = new Date(+first + index * 86_400_000);
    const day = date.toISOString().slice(0, 10);
    return { day, future: day > today };
  });
  const start = calendarDayStart(first.getUTCFullYear(), first.getUTCMonth() + 1, first.getUTCDate(), timeZone);
  const end = calendarDayStart(civil.getUTCFullYear(), civil.getUTCMonth() + 1, civil.getUTCDate() + 1, timeZone);
  return { cells, start: +start, end: +end, from: start.toISOString(), to: end.toISOString() };
}

/** 日期按应用时区归属，四类互斥 Token 共用现有求和口径。 */
export function tokenActivityTotals(
  buckets: readonly TokenBucket[],
  plan: ReturnType<typeof tokenActivityPlan>,
  vendor: string,
  timeZone: AppTimeZone = null,
  allowedVendors?: DashboardItems,
) {
  const totals = new Map(plan.cells.filter(cell => !cell.future).map(cell => [cell.day, 0]));
  for (const bucket of buckets) {
    const at = Date.parse(bucket.start);
    if (
      !Number.isFinite(at)
      || at < plan.start
      || at >= plan.end
      || (allowedVendors && !isDashboardVendorVisible(bucket.vendor, allowedVendors))
      || (vendor !== "all" && sourceId(bucket.vendor) !== vendor)
    ) continue;
    const day = dateKey(new Date(at), timeZone);
    if (totals.has(day)) totals.set(day, totals.get(day)! + sumTokens([bucket]).total);
  }
  return plan.cells.map(cell => cell.future ? null : totals.get(cell.day)!);
}

export function tokenActivityLevel(value: number, peak: number) {
  return value <= 0 || peak <= 0 ? 0 : Math.min(4, Math.ceil(value / peak * 4));
}
