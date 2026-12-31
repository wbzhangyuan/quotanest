import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import UsageTrend from "./UsageTrend.svelte";
import { periodBounds } from "./lib/dashboard";

describe("趋势时间轴", () => {
  const plan = periodBounds("day", "2026-09-24", "", "", "Asia/Shanghai");
  const last = { vendor: "codex", model: "gpt", start: new Date(plan.end - 900000).toISOString(), input: 1, output: 2, cacheRead: 3, cacheWrite: 4 };
  it("右端显示 23:59，同时保留 23:45 桶及空白段压缩标记", () => {
    const html = render(UsageTrend, { props: { buckets: [last], start: plan.start, end: plan.end, timeZone: "Asia/Shanghai" } }).body;
    expect(html).toContain("23:59");
    expect(html).toContain(`data-bin-start="${plan.end - 900000}"`);
    expect(html).toContain("无用量时段已压缩");
    expect(html).not.toContain("NaN");
  });
  it("切换至零值维度仍保留总用量对应的横轴位置", () => {
    const html = render(UsageTrend, { props: { buckets: [{ ...last, cacheWrite: 0 }], start: plan.start, end: plan.end, metric: "cacheWrite", timeZone: "Asia/Shanghai" } }).body;
    expect(html).toContain("无用量时段已压缩");
    expect(html).toContain(`data-bin-start="${plan.end - 900000}"`);
  });
  it("全零范围保留完整日边界且不显示压缩标记", () => {
    const html = render(UsageTrend, { props: { buckets: [], start: plan.start, end: plan.end, timeZone: "Asia/Shanghai" } }).body;
    expect(html).toContain("00:00"); expect(html).toContain("23:59");
    expect(html).not.toContain("无用量时段已压缩");
  });
});
