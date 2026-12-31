import type { TokenBucket } from "$protocol/TokenBucket";
import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
import { costSummary, costLabel, speedSummary, speedLabel } from "./usage-metrics";
import { sumTokens } from "./tokens";
import { calendarDayStart, dateKey, type AppTimeZone } from "./time-zone";
export { dateKey } from "./time-zone";

const quarterHour = 15 * 60 * 1000;

/** 按应用时区的自然日取界限。 */
export function dayBounds(day: string, timeZone: AppTimeZone = null): [number, number] {
  const [year, month, date] = day.split("-").map(Number);
  return [+calendarDayStart(year, month, date, timeZone), +calendarDayStart(year, month, date + 1, timeZone)];
}

export function modelRows(buckets: readonly TokenBucket[]) {
  const groups = new Map<string, { vendor: string; model: string; buckets: TokenBucket[] }>();
  for (const bucket of buckets) {
    const key = JSON.stringify([bucket.vendor, bucket.model]);
    const row = groups.get(key) ?? { vendor: bucket.vendor, model: bucket.model, buckets: [] };
    row.buckets.push(bucket);
    groups.set(key, row);
  }
  return [...groups.values()].map(({ vendor, model, buckets }) => ({ vendor, model, ...sumTokens(buckets) }))
    .sort((a, b) => b.total - a.total || a.model.localeCompare(b.model));
}

/**
 * 补齐空的 15 分钟周期；零用量保持零柱高。
 * 桶起点由协议保证已对齐到 UTC 15 分钟边界，这里只按同一步长补位，不重新分桶。
 */
export function trendBuckets(buckets: readonly TokenBucket[], start: number, end: number) {
  const first = Math.floor(start / quarterHour) * quarterHour;
  const bins = Array.from({ length: Math.max(0, Math.ceil((end - first) / quarterHour)) }, (_, i) => ({
    at: first + i * quarterHour, claude: 0, codex: 0, other: 0, total: 0,
  }));
  for (const bucket of buckets) {
    const bin = bins[Math.floor((Date.parse(bucket.start) - first) / quarterHour)];
    if (!bin) continue;
    const total = sumTokens([bucket]).total;
    bin[bucket.vendor === "claude" ? "claude" : bucket.vendor === "codex" ? "codex" : "other"] += total;
    bin.total += total;
  }
  return bins;
}

export type DashboardRange = "day" | "week" | "month" | "custom";
export type UsageMetric = "total" | "input" | "output" | "cacheRead" | "cacheWrite";
export const sources = [
  { id: "claude", name: "Claude", color: "var(--dash-claude)" },
  { id: "gpt", name: "GPT", color: "#229b86" },
  { id: "codex", name: "Codex", color: "var(--dash-blue)" },
  { id: "antigravity", name: "Antigravity", color: "#0ea5e9" },
  { id: "gemini-app", name: "Gemini App", color: "#4285f4" },
  { id: "google-ai-ultra", name: "Google AI Ultra (第三方)", color: "#7c3aed" },
  { id: "pi", name: "Pi", color: "#f97316" },
  { id: "opencode", name: "OpenCode", color: "#14b8a6" },
  { id: "gemini", name: "Gemini CLI", color: "#3b82f6" },
  { id: "copilot", name: "GitHub Copilot", color: "#6366f1" },
  { id: "cursor", name: "Cursor", color: "#8b5cf6" },
  { id: "kimi", name: "Kimi CLI", color: "#ec4899" },
  { id: "deepseek", name: "DeepSeek", color: "#8951db" },
  { id: "glm", name: "GLM / ZCode", color: "#06b6d4" },
  { id: "cline", name: "Cline", color: "#84cc16" },
  { id: "roo", name: "Roo Code", color: "#eab308" },
  { id: "goose", name: "Goose", color: "#f43f5e" },
  { id: "kiro", name: "Kiro", color: "#a855f7" },
  { id: "amp", name: "Amp", color: "#ef4444" },
  { id: "droid", name: "Factory Droid", color: "#10b981" },
  { id: "qwen", name: "Qwen Code", color: "#6d28d9" },
  { id: "windsurf", name: "Windsurf", color: "#0284c7" },
  { id: "other", name: "其他", color: "#9299aa" },
];
export function sourceId(vendor: string): string {
  return sources.some(source => source.id === vendor) ? vendor : "other";
}
export function sourceName(vendor: string): string {
  return sources.find(source => source.id === vendor)?.name ?? vendor;
}
export function sourceRows(buckets: readonly TokenBucket[]) {
  return sources.map(source => ({ ...source, ...sumTokens(buckets.filter(bucket => sourceId(bucket.vendor) === source.id)) }));
}

/** 自然日加减使用日历，不把夏令时的一天固定为 24 小时。 */
export function offsetDate(day: string, amount: number): string {
  const [year, month, date] = day.split("-").map(Number);
  return new Date(Date.UTC(year, month - 1, date + amount)).toISOString().slice(0, 10);
}
export function periodBounds(range: DashboardRange, day: string, customStart: string, customEnd: string, timeZone: AppTimeZone = null) {
  const last = range === "custom" ? customEnd : day;
  const first = range === "custom" ? customStart : offsetDate(last, range === "week" ? -6 : range === "month" ? -29 : 0);
  const days = Math.round((Date.parse(last) - Date.parse(first)) / 86400000) + 1;
  if (!Number.isFinite(days) || days < 1 || days > 183) throw new Error("请选择 1 至 183 天的有效日期范围");
  const start = dayBounds(first, timeZone)[0];
  const end = dayBounds(last, timeZone)[1];
  return { start, end, previousStart: dayBounds(offsetDate(first, -days), timeZone)[0], days, first, last };
}
export function changeRate(current: number, previous: number, available: boolean) {
  if (!available) return { direction: "unknown", text: "—", description: "暂无对比" };
  if (previous === 0) return { direction: current > 0 ? "up" : "flat", text: current > 0 ? "新增" : "0%", description: "前期为零" };
  const rate = (current - previous) / previous * 100;
  return { direction: rate > 0 ? "up" : rate < 0 ? "down" : "flat", text: `${Math.abs(rate).toLocaleString("zh-CN", { maximumFractionDigits: 1 })}%`, description: "按已入账记录比较" };
}

/** 单日 15 分钟、多日自然日，所有 Token 维度共享相同分桶。 */
export function dashboardTrend(buckets: readonly TokenBucket[], start: number, end: number, metric: UsageMetric, timeZone: AppTimeZone = null) {
  const daily = end - start > 26 * 3600000;
  const edges = [start];
  while (edges.at(-1)! < end) {
    const previous = edges.at(-1)!;
    const next = daily ? dayBounds(dateKey(new Date(previous), timeZone), timeZone)[1] : previous + quarterHour;
    edges.push(Math.min(next, end));
  }
  const bins = edges.slice(0, -1).map(at => ({ at, values: sources.map(() => 0), total: 0 }));
  let cursor = 0;
  for (const bucket of [...buckets].sort((a, b) => Date.parse(a.start) - Date.parse(b.start))) {
    const at = Date.parse(bucket.start);
    if (at < start || at >= end) continue;
    while (cursor + 1 < bins.length && at >= edges[cursor + 1]) cursor++;
    const value = metric === "total" ? sumTokens([bucket]).total : bucket[metric];
    bins[cursor].values[sources.findIndex(source => source.id === sourceId(bucket.vendor))] += value;
    bins[cursor].total += value;
  }
  return bins;
}

/** 压缩连续空桶的展示宽度；仍保留原桶索引，供绘图和悬停共用。 */
export function trendLayout(bins: readonly { total: number }[]) {
  const segments: { first: number; last: number; compressed: boolean; left: number; right: number }[] = [];
  const hasUsage = bins.some(bin => bin.total > 0);
  let weight = 0;
  for (let first = 0; first < bins.length;) {
    let next = first + 1;
    if (hasUsage && bins[first].total === 0) {
      while (next < bins.length && bins[next].total === 0) next++;
    }
    const compressed = next - first >= 4;
    if (!compressed) next = first + 1;
    const width = compressed ? 2 : 1;
    segments.push({ first, last: next - 1, compressed, left: weight, right: weight + width });
    weight += width;
    first = next;
  }
  return segments.map(segment => ({ ...segment, left: segment.left / weight, right: segment.right / weight }));
}

export type DetailGroup = "device" | "model";
export function detailRows(buckets: readonly TokenBucket[], group: DetailGroup, device: string, speeds: readonly UsageSpeedBucket[] = []) {
  const groups = group === "model" ? modelRows(buckets) : [...new Set(buckets.map(bucket => bucket.vendor))].map(vendor => ({
    vendor, model: "全部模型", ...sumTokens(buckets.filter(bucket => bucket.vendor === vendor)),
  })).sort((a, b) => b.total - a.total);
  return groups.map(row => {
    const included = buckets.filter(bucket => bucket.vendor === row.vendor && (group === "device" || bucket.model === row.model));
    return { ...row, ...costSummary(included), ...speedSummary(included, speeds), id: JSON.stringify([group, row.vendor, row.model]), device };
  });
}
export type DetailRow = ReturnType<typeof detailRows>[number];
export function usageCsv(rows: readonly DetailRow[], period: string): string {
  const escape = (value: string | number) => {
    const text = String(value);
    const safe = /^[\s]*[=+\-@|]/.test(text) ? `'${text}` : text;
    return `"${safe.replaceAll('"', '""')}"`;
  };
  const data = [["统计区间", "来源", "模型", "设备", "Token 合计", "输入", "输出", "缓存命中", "缓存写入", "估算成本 (USD)", "估算速度 (tok/s)"],
    ...rows.map(row => [period, sourceName(row.vendor), row.model, row.device, row.total, row.input, row.output, row.cacheRead, row.cacheWrite, costLabel(row), speedLabel(row.tokensPerSecond)])];
  return data.map(row => row.map(escape).join(",")).join("\r\n");
}
