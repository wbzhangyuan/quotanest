import { describe, expect, it } from "vitest";
import compactTokensFixture from "../../../../protocol/fixtures/compact-tokens.json";
import { axisTokenLabel, formatOverviewTokens, usagePlan } from "./usage-history";

describe("弹窗日历周期", () => {
  it("日使用当天零点且每柱一个实际小时", () => {
    const plan = usagePlan("day", new Date(2026, 8, 21, 17, 42));
    expect(plan.labels).toHaveLength(24);
    expect(+new Date(plan.boundaries[0])).toBe(+new Date(2026, 8, 21));
    expect(+new Date(plan.boundaries.at(-1)!)).toBe(+new Date(2026, 8, 22));
    expect(plan.boundaries.every((at, i, all) => i === 0 || +new Date(at) - +new Date(all[i - 1]) === 3_600_000)).toBe(true);
  });
  it("周从周一开始，周日不跳到下一周，支持跨年", () => {
    const plan = usagePlan("week", new Date(2027, 0, 3, 12));
    expect(plan.labels).toEqual(["周一", "周二", "周三", "周四", "周五", "周六", "周日"]);
    expect(+new Date(plan.boundaries[0])).toBe(+new Date(2026, 11, 28));
    expect(+new Date(plan.boundaries.at(-1)!)).toBe(+new Date(2027, 0, 4));
  });
  it("月按真实天数补齐，年固定十二个月", () => {
    expect(usagePlan("month", new Date(2024, 1, 15)).labels).toHaveLength(29);
    expect(usagePlan("month", new Date(2026, 1, 15)).labels).toHaveLength(28);
    expect(usagePlan("month", new Date(2026, 0, 15)).labels).toHaveLength(31);
    const year = usagePlan("year", new Date(2026, 8, 21));
    expect(year.labels).toHaveLength(12);
    expect(+new Date(year.boundaries.at(-1)!)).toBe(+new Date(2027, 0, 1));
  });
  it("夏令时日按真实小时数量生成，无丢失或重叠区间", () => {
    for (const now of [new Date(2026, 2, 8, 12), new Date(2026, 10, 1, 12)]) {
      const plan = usagePlan("day", now);
      const hours = (+new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1) - +new Date(now.getFullYear(), now.getMonth(), now.getDate())) / 3_600_000;
      expect(plan.labels).toHaveLength(hours);
      expect(new Set(plan.boundaries).size).toBe(hours + 1);
    }
  });
});

describe("K/M/B 缩写与 Rust 同表（docs/12 B3）", () => {
  it("protocol/fixtures/compact-tokens.json 每一行两端一致", () => {
    for (const [value, label] of compactTokensFixture as [number, string][]) {
      expect(axisTokenLabel(value), `${value}`).toBe(label);
    }
  });
});

describe("总览 Token 格式", () => {
  it.each([
    [0, "0"], [1, "<0.1K"], [50, "0.1K"], [999, "1.0K"], [999_949, "999.9K"],
    [999_950, "1.0M"], [999_950_000, "1.0B"], [29_500_000_000, "29.5B"],
  ])("将 %i 显示为 %s", (value, label) => {
    expect(formatOverviewTokens(value)).toBe(label);
  });
});
