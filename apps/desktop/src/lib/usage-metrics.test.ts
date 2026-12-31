import { describe, expect, it } from "vitest";
import type { TokenBucket } from "$protocol/TokenBucket";
import { cacheHitRate, costSummary, costLabel, modelPrice, speedSummary, speedLabel } from "./usage-metrics";
import { detailRows, usageCsv } from "./dashboard";
const bucket: TokenBucket = { start: "2026-10-08T00:00:00Z", vendor: "codex", model: "gpt-6.1-sol", input: 1000, output: 500, cacheRead: 200, cacheWrite: 100 };

describe("cc-switch 标准价格与用量口径", () => {
  it("四类已拆分 Token 各计一次；缓存命中率不包含输出", () => {
    expect(costSummary([bucket]).costUsd).toBeCloseTo(.00727, 10);
    expect(cacheHitRate([bucket])).toBeCloseTo(200 / 1300);
    expect(cacheHitRate([{ ...bucket, output: 0 }])).toBe(cacheHitRate([bucket]));
    expect(cacheHitRate([])).toBe(0);
  });
  it("未知模型不计为零成本，混合汇总注明部分且零用量为零", () => {
    const unknown = { ...bucket, model: "unknown-unpriced-model" };
    expect(costLabel(costSummary([unknown]))).toBe("未定价");
    expect(costLabel(costSummary([bucket, unknown]))).toBe("$0.0073（部分）");
    expect(costLabel(costSummary([]))).toBe("$0.0000");
    expect(costLabel(costSummary([{ ...bucket, input: 1, output: 0, cacheRead: 0, cacheWrite: 0 }]))).toBe("<$0.0001");
  });
  it("已知日期、推理与分层档位可归一化；2026-12 新模型均已定价且不猜未知型号", () => {
    expect(modelPrice("openai/gpt-6.1-sol-high")).toEqual(modelPrice("gpt-6.1-sol"));
    expect(modelPrice("gpt-6.1-sol-2026-10-01")).toEqual(modelPrice("gpt-6.1-sol"));
    expect(modelPrice("claude-sonnet-4.5")).toEqual(modelPrice("claude-sonnet-4-5"));
    expect(modelPrice("gpt-6.2-sol")).toEqual([2, 10, 0.2, 2.5]);
    expect(modelPrice("gpt-6.3-astra")).toEqual([8, 40, 0.4, 10]);
    expect(modelPrice("gemini-4-neon-high")).toEqual([3, 15, 0.15, 0]);
    expect(modelPrice("gemini-4-hydrogen-tiered-high")).toEqual([1.5, 7.5, 0.075, 0]);
    expect(modelPrice("gemini-helium-high")).toEqual([1.5, 7.5, 0.075, 0]);
    expect(modelPrice("gemini-4-carbon-medium")).toEqual([4, 20, 0.2, 0]);
    expect(modelPrice("codex-auto-review")).toEqual([0.2, 1.2, 0.02, 0.25]);
    expect(modelPrice("gpt-6.1-sol-max")).toBeNull();
    expect(modelPrice("gpt-6.1-sol-custom")).toBeNull();
    expect(modelPrice("constructor")).toBeNull();
  });
});
describe("明细速度与导出", () => {
  const second = { ...bucket, start: "2026-10-08T00:15:00Z" };
  const speeds = [
    { start: bucket.start, vendor: bucket.vendor, model: bucket.model, output: 500, durationMs: 1000, samples: 1 },
    { start: second.start, vendor: bucket.vendor, model: bucket.model, output: 500, durationMs: 9000, samples: 1 },
    { start: bucket.start, vendor: "claude", model: bucket.model, output: 2000, durationMs: 1000, samples: 1 },
  ];
  it("以总输出/总耗时加权，筛选排除其他时间与来源", () => {
    expect(speedSummary([bucket, second], speeds)).toEqual({ tokensPerSecond: 100, speedSamples: 2 });
    expect(speedSummary([bucket], speeds).tokensPerSecond).toBe(500);
    expect(speedSummary([bucket], []).tokensPerSecond).toBeNull();
    expect(speedLabel(null)).toBe("—");
    expect(speedLabel(29.4)).toBe("≈29 tok/s");
  });
  it("按设备仍按各模型分别计价，表格与 CSV 保留未知费用和估算速度", () => {
    const unknown = { ...bucket, model: "unknown-unpriced-model" };
    const rows = detailRows([bucket, second, unknown], "model", "本机", speeds);
    const priced = rows.find(row => row.model === bucket.model)!;
    expect(priced.costUsd).toBeCloseTo(.01454);
    expect(priced.tokensPerSecond).toBe(100);
    const device = detailRows([bucket, unknown], "device", "本机", speeds)[0];
    expect(costLabel(device)).toBe("$0.0073（部分）");
    const csv = usageCsv(rows, "今天");
    expect(csv).toContain('"估算成本 (USD)","估算速度 (tok/s)"');
    expect(csv).toContain('"未定价","—"');
    expect(csv).toContain('"$0.0145","≈100 tok/s"');
    expect(csv).not.toContain("操作");
  });
});
