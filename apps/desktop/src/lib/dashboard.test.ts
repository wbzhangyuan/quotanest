import { periodBounds, changeRate, dashboardTrend, trendLayout, detailRows, usageCsv, sourceRows } from "./dashboard";
import { describe, expect, it } from "vitest";
import type { TokenBucket } from "$protocol/TokenBucket";
import { dayBounds, dateKey, modelRows, trendBuckets } from "./dashboard";
import { filterUsage, sumTokens } from "./tokens";

const day = "2026-09-21";
const [start, end] = dayBounds(day);
const bucket = (at: number, vendor = "codex", model = "model-a"): TokenBucket => ({
  start: new Date(at).toISOString(), vendor, model, input: 20, output: 10, cacheRead: 60, cacheWrite: 10,
});

describe("主界面用量聚合", () => {
  it("本地日期起止与日期控件一致，零点包含、次日零点排除", () => {
    expect(dateKey(new Date(start))).toBe(day);
    expect(new Date(start).getHours()).toBe(0);
    expect(filterUsage([bucket(start - 1), bucket(start), bucket(end)], "all", start, end)).toHaveLength(1);
  });
  it("厂商筛选同时约束四类用量、总量及模型明细，同名模型不串厂商", () => {
    const all = [bucket(start), bucket(start + 900000), bucket(start, "claude")];
    expect(sumTokens(all)).toEqual({ input: 60, output: 30, cacheRead: 180, cacheWrite: 30, total: 300 });
    expect(modelRows(all)).toHaveLength(2);
    const filtered = filterUsage(all, "codex", start, end);
    expect(sumTokens(filtered).total).toBe(200);
    expect(modelRows(filtered)[0].total).toBe(200);
  });
  it("15 分钟趋势补零且两厂商堆叠总量与汇总相等", () => {
    const all = [bucket(start), bucket(start, "claude"), bucket(start + 1800000)];
    const bins = trendBuckets(all, start, start + 3600000);
    expect(bins).toHaveLength(4);
    expect(bins[0]).toMatchObject({ claude: 100, codex: 100, total: 200 });
    expect(bins[1].total).toBe(0);
    expect(bins.reduce((sum, bin) => sum + bin.total, 0)).toBe(sumTokens(all).total);
  });
  it("忽略非法日期和范围外记录；空状态不产生 NaN", () => {
    expect(filterUsage([{ ...bucket(start), start: "bad-date" }, bucket(end)], "all", start, end)).toEqual([]);
    expect(sumTokens([]).total).toBe(0);
    expect(modelRows([])).toEqual([]);
  });
});

describe("完整仪表盘历史与导出", () => {
  it("跨年 7 天与前一等长区间连续，夏令时按日历边界统计", () => {
    const plan = periodBounds("week", "2026-01-03", "", "", "Asia/Shanghai");
    expect(plan.first).toBe("2025-12-28"); expect(plan.days).toBe(7);
    expect(plan.previousStart).toBe(Date.parse("2025-12-20T16:00:00Z"));
    const dst = periodBounds("day", "2026-03-08", "", "", "America/New_York");
    expect(dst.end - dst.start).toBe(23 * 3600000);
    expect(() => periodBounds("custom", "", "2026-09-20", "2026-09-01")).toThrow();
    expect(() => periodBounds("custom", "", "2026-01-01", "2026-12-31")).toThrow();
  });
  it("涨跌、零基数、缺失前期均有独立语义", () => {
    expect(changeRate(75, 100, true)).toMatchObject({ direction: "down", text: "25%" });
    expect(changeRate(125, 100, true)).toMatchObject({ direction: "up", text: "25%" });
    expect(changeRate(5, 0, true).text).toBe("新增");
    expect(changeRate(0, 0, true).text).toBe("0%");
    expect(changeRate(5, 0, false).description).toBe("暂无对比");
  });
  it("多日趋势保留每个自然日，四维切换仅计算指定维度", () => {
    const plan = periodBounds("week", "2026-03-10", "", "", "America/New_York");
    const bucket = { start: "2026-03-08T07:00:00Z", vendor: "codex", model: "gpt", input: 10, output: 2, cacheRead: 30, cacheWrite: 1 };
    const bins = dashboardTrend([bucket], plan.start, plan.end, "output", "America/New_York");
    expect(bins).toHaveLength(7); expect(bins.reduce((n,b) => n+b.total,0)).toBe(2);
    expect(dashboardTrend([bucket], plan.start, plan.end, "total", "America/New_York").reduce((n,b) => n+b.total,0)).toBe(43);
  });
  it("明细保留真实模型，CSV 转义与公式前缀安全", () => {
    const buckets = [{ start: "2026-09-22T00:00:00Z", vendor: "codex", model: '=model,"x"', input: 10, output: 2, cacheRead: 30, cacheWrite: 1 }];
    const rows = detailRows(buckets, "model", "本机");
    expect(rows[0].device).toBe("本机"); expect(rows[0].total).toBe(43);
    expect(usageCsv(rows, "今天")).toContain('"\'=model,""x"""');
    expect(usageCsv(rows, "今天")).toContain('"43","10","2","30","1"');
    expect(sourceRows(buckets).find(row=>row.id === "codex")?.total).toBe(43);
    const agyBuckets = [{ start: "2026-09-22T00:00:00Z", vendor: "antigravity", model: "gemini-4-neon-high", input: 200, output: 50, cacheRead: 1000, cacheWrite: 0 }];
    expect(sourceRows(agyBuckets).find(row => row.id === "antigravity")?.total).toBe(1250);
    expect(detailRows(agyBuckets, "model", "本机")[0]).toMatchObject({ vendor: "antigravity", model: "gemini-4-neon-high", total: 1250 });
  });
  it("制表符、回车、竖线、前导空格开头的模型名都应加公式前缀", () => {
    const names = ["\t=SUM(A1)", "\r=1+1", "|cmd", " =1", "=1"];
    for (const name of names) {
      const buckets = [{ start: "2026-09-22T00:00:00Z", vendor: "codex", model: name, input: 1, output: 0, cacheRead: 0, cacheWrite: 0 }];
      const rows = detailRows(buckets, "model", "本机");
      const csv = usageCsv(rows, "今天");
      const escaped = name.replaceAll('"', '""');
      expect(csv, `模型名 ${JSON.stringify(name)} 应带公式前缀`).toContain(`"'${escaped}"`);
    }
  });
});

describe("趋势完整日边界与空闲段压缩", () => {
  it("23:45 桶及日末记录均计入，次日零点不计入，五维总量一致", () => {
    const plan = periodBounds("day", "2026-09-24", "", "", "Asia/Shanghai");
    const data = [bucket(plan.end - 900000), bucket(plan.end - 1), bucket(plan.end)];
    for (const [metric, total] of [["total", 200], ["input", 40], ["output", 20], ["cacheRead", 120], ["cacheWrite", 20]] as const) {
      const bins = dashboardTrend(data, plan.start, plan.end, metric, "Asia/Shanghai");
      expect(bins).toHaveLength(96);
      expect(bins.at(-1)?.total).toBe(total);
      expect(bins.reduce((sum, bin) => sum + bin.total, 0)).toBe(total);
    }
  });
  it.each([["2026-03-08", 92], ["2026-11-01", 100]] as const)("夏令时 %s 的最后一桶仍覆盖日末", (day, count) => {
    const plan = periodBounds("day", day, "", "", "America/New_York");
    const bins = dashboardTrend([bucket(plan.end - 1)], plan.start, plan.end, "total", "America/New_York");
    expect(bins).toHaveLength(count);
    expect(bins.at(-1)?.total).toBe(100);
  });
  it("压缩前后、内部空闲段，原桶覆盖完整且有用量桶宽度一致", () => {
    const bins = Array.from({ length: 96 }, (_, i) => ({ total: [24, 25, 60, 95].includes(i) ? 100 : 0 }));
    const segments = trendLayout(bins);
    expect(segments.filter(segment => segment.compressed).map(segment => [segment.first, segment.last])).toEqual([[0, 23], [26, 59], [61, 94]]);
    expect(segments.flatMap(segment => Array.from({ length: segment.last - segment.first + 1 }, (_, i) => segment.first + i))).toEqual(bins.map((_, i) => i));
    expect(segments[0].left).toBe(0); expect(segments.at(-1)?.right).toBe(1);
    const used = segments.filter(segment => bins[segment.first].total > 0);
    expect(used).toHaveLength(4);
    for (const segment of used) expect(segment.right - segment.left).toBeCloseTo(0.1);
    expect(segments[0].right).toBeLessThan(24 / 96);
  });
  it("全零、满用量、短空段和空数组不误压缩，也不产生非法坐标", () => {
    for (const values of [[], [0, 0, 0, 0], [1, 1, 1, 1], [1, 0, 0, 0, 1]]) {
      const segments = trendLayout(values.map(total => ({ total })));
      expect(segments).toHaveLength(values.length);
      expect(segments.every(segment => !segment.compressed && Number.isFinite(segment.left) && Number.isFinite(segment.right))).toBe(true);
    }
  });
});
