import { describe, expect, it } from "vitest";
import { dateAllowed, monthDays, shiftMonth } from "./date-picker";

describe("日期选择日历", () => {
  it("按周一开始补齐六周，跨年仍保留连续日期", () => {
    const days = monthDays("2026-01");
    expect(days).toHaveLength(42);
    expect(days[0]).toBe("2025-12-29");
    expect(days.at(-1)).toBe("2026-02-08");
    expect(new Set(days).size).toBe(42);
  });
  it("周日开月时前补六天，周一开月时不多补一周", () => {
    expect(monthDays("2026-02")[0]).toBe("2026-01-26");
    expect(monthDays("2026-06")[0]).toBe("2026-06-01");
  });
  it("翻月处理闰年、短月和跨年", () => {
    expect(shiftMonth("2024-01-31", 1)).toBe("2024-02-29");
    expect(shiftMonth("2026-03-31", -1)).toBe("2026-02-28");
    expect(shiftMonth("2026-12-31", 1)).toBe("2027-01-31");
  });
  it("允许边界当天，拒绝起止之外的日期", () => {
    expect(dateAllowed("2026-09-20", "2026-09-20", "2026-09-26")).toBe(true);
    expect(dateAllowed("2026-09-26", "2026-09-20", "2026-09-26")).toBe(true);
    expect(dateAllowed("2026-09-19", "2026-09-20", "2026-09-26")).toBe(false);
    expect(dateAllowed("2026-09-27", undefined, "2026-09-26")).toBe(false);
  });
});
