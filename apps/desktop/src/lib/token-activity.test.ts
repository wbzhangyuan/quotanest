import { describe, expect, it } from "vitest";
import type { TokenBucket } from "$protocol/TokenBucket";
import { tokenActivityPlan, tokenActivityTotals, tokenActivityLevel } from "../../../../plugins/usage/ui/token-activity";

const bucket = (start: string, vendor = "codex"): TokenBucket => ({ start, vendor, model: "model", input: 1, output: 2, cacheRead: 3, cacheWrite: 4 });

describe("Token 活动日历", () => {
  it("固定十三列，每列从周一到周日，未来日格留空", () => {
    const plan = tokenActivityPlan("2026-10-14", "Asia/Taipei");
    expect(plan.cells).toHaveLength(13 * 7);
    expect(plan.cells[0].day).toBe("2026-07-20");
    expect(plan.cells[84].day).toBe("2026-10-12");
    expect(plan.cells[86]).toEqual({ day: "2026-10-14", future: false });
    expect(plan.cells[87]).toEqual({ day: "2026-10-15", future: true });
    expect(plan.to).toBe("2026-10-14T16:00:00.000Z");
  });
  it("跨年和闰日按日历连续排列", () => {
    const plan = tokenActivityPlan("2024-03-01", "UTC");
    const days = plan.cells.map(cell => cell.day);
    expect(days).toContain("2023-12-31");
    expect(days).toContain("2024-01-01");
    expect(days).toContain("2024-02-29");
    expect(new Set(days).size).toBe(91);
  });
  it("按所选时区归日，来源筛选与四类 Token 相加保持一致，区间外记录排除", () => {
    const plan = tokenActivityPlan("2026-10-14", "Asia/Taipei");
    const rows = [bucket("2026-10-13T15:59:59Z"), bucket("2026-10-13T16:00:00Z"), bucket("2026-10-13T16:00:00Z", "claude"),
      bucket(plan.to), bucket("2020-01-01T00:00:00Z"), bucket("invalid")];
    const totals = tokenActivityTotals(rows, plan, "all", "Asia/Taipei");
    expect(totals[85]).toBe(10);
    expect(totals[86]).toBe(20);
    expect(totals[87]).toBeNull();
    expect(tokenActivityTotals(rows, plan, "codex", "Asia/Taipei")[86]).toBe(10);
    expect(tokenActivityTotals(rows, plan, "all", "Asia/Taipei", { codex: true, claude: false, antigravity: true, vendors: {} })[86]).toBe(10);
  });
  it("夏令时的二十三小时日和二十五小时日都取实际午夜边界", () => {
    for (const [day, start, end, hours] of [
      ["2026-03-08", "2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z", 23],
      ["2026-11-01", "2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z", 25],
    ] as const) {
      const plan = tokenActivityPlan(day, "America/New_York");
      const totals = tokenActivityTotals([bucket(start), bucket(new Date(Date.parse(end) - 1).toISOString()), bucket(end)], plan, "all", "America/New_York");
      expect(totals.at(-1)).toBe(20);
      expect(plan.end - Date.parse(start)).toBe(hours * 3600000);
    }
  });
  it("零用量与四档颜色单调对应，极小正数仍有颜色", () => {
    expect([0, 1, 25, 26, 50, 51, 75, 76, 100].map(value => tokenActivityLevel(value, 100))).toEqual([0, 1, 1, 2, 2, 3, 3, 4, 4]);
    expect(tokenActivityLevel(0, 0)).toBe(0);
  });
});
