import type { TokenBucket } from "$protocol/TokenBucket";
import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
import catalog from "./model-pricing.json";
import { sumTokens } from "./tokens";

const prices: Record<string, readonly number[]> = catalog.prices;
export const pricingNote = `${catalog.version} 标准价格 · USD 估算；不含订阅、折扣、长上下文加价或自定义倍率`;
export const speedNote = "会话估算速度，含首字等待；仅汇总输出 ≥200 Token、耗时 ≥1 秒且 ≤1 小时的完整响应";

/** 精确名称优先；仅去除已知命名空间、日期及推理档位，不猜测未定价模型。 */
export function modelPrice(model: string): readonly number[] | null {
  const name = model.trim().toLowerCase().split("/").at(-1)!.split(":")[0].replaceAll("@", "-").replace(/\[1m\]$/, "").trim();
  const queue = [name];
  const seen = new Set<string>();
  for (let index = 0; index < queue.length; index++) {
    const candidate = queue[index];
    if (seen.has(candidate)) continue;
    seen.add(candidate);
    if (Object.hasOwn(prices, candidate)) return prices[candidate];
    const stripped = candidate.replace(/^(?:openai|anthropic|bedrock|global)\./, "").replace(/-v\d+$/, "").replace(/-(?:\d{8}|\d{4}-\d{2}-\d{2})$/, "").replace(/-(?:minimal|low|medium|high|xhigh)$/, "").replace(/-tiered$/, "");
    if (stripped !== candidate) queue.push(stripped);
    if (candidate.startsWith("claude-") && candidate.includes(".")) queue.push(candidate.replaceAll(".", "-"));
  }
  return null;
}

export function costSummary(buckets: readonly TokenBucket[]) {
  let costUsd = 0;
  let pricedTokens = 0;
  let unpricedTokens = 0;
  for (const bucket of buckets) {
    const total = sumTokens([bucket]).total;
    if (!total) continue;
    const price = modelPrice(bucket.model);
    if (!price) { unpricedTokens += total; continue; }
    pricedTokens += total;
    // 账本已拆分四类 Token，输入不能再次扣除缓存。
    costUsd += (bucket.input * price[0] + bucket.output * price[1] + bucket.cacheRead * price[2] + bucket.cacheWrite * price[3]) / 1_000_000;
  }
  return { costUsd, pricedTokens, unpricedTokens };
}
export type CostSummary = ReturnType<typeof costSummary>;
export function costLabel(cost: CostSummary, compact = false) {
  if (cost.unpricedTokens && !cost.pricedTokens) return "未定价";
  const digits = compact && cost.costUsd >= .01 ? 2 : 4;
  const amount = cost.costUsd > 0 && cost.costUsd < .0001 ? "<$0.0001" : `$${cost.costUsd.toLocaleString("en-US", { minimumFractionDigits: digits, maximumFractionDigits: digits })}`;
  return `${amount}${cost.unpricedTokens && !compact ? "（部分）" : ""}`;
}
export function costDescription(cost: CostSummary, formatTokens = (value: number) => value.toLocaleString("zh-CN")) {
  return `${pricingNote}${cost.unpricedTokens ? `；${formatTokens(cost.unpricedTokens)} Token 未定价，未计入费用` : ""}`;
}
export function cacheHitRate(buckets: readonly TokenBucket[]) {
  const totals = sumTokens(buckets);
  const input = totals.input + totals.cacheRead + totals.cacheWrite;
  return input ? totals.cacheRead / input : 0;
}
const bucketKey = (bucket: { start: string; vendor: string; model: string }) => JSON.stringify([Date.parse(bucket.start), bucket.vendor, bucket.model]);
/** 只匹配当前筛选后的用量桶，输出 / 耗时加权汇总。 */
export function speedSummary(buckets: readonly TokenBucket[], speeds: readonly UsageSpeedBucket[]) {
  const keys = new Set(buckets.map(bucketKey));
  let output = 0; let durationMs = 0; let speedSamples = 0;
  for (const speed of speeds) {
    if (!keys.has(bucketKey(speed)) || speed.durationMs <= 0 || speed.output < 0 || speed.samples <= 0) continue;
    output += speed.output; durationMs += speed.durationMs; speedSamples += speed.samples;
  }
  return { tokensPerSecond: durationMs ? output / (durationMs / 1000) : null, speedSamples };
}
export function speedLabel(value: number | null) {
  return value === null ? "—" : `≈${value.toLocaleString("zh-CN", { maximumFractionDigits: value >= 1 ? 0 : 1 })} tok/s`;
}
