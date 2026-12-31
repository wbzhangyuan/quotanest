// Token 桶的过滤与求和：前端唯一的一份实现。
// 弹窗卡片的「今日 token」、主界面的汇总、明细、趋势都从这里取数，不各写各的加法。

import type { TokenBucket } from "$protocol/TokenBucket";

/** 协议里的四项互斥计数，顺序与主界面的分列一致。 */
export const tokenFields = ["input", "output", "cacheRead", "cacheWrite"] as const;
export const tokenLabels = ["输入", "输出", "缓存命中", "缓存写入"];
export type TokenTotals = Record<(typeof tokenFields)[number], number> & { total: number };

/**
 * 按 vendor 与起点区间筛桶：`vendor` 为 `"all"` 不过滤厂商；区间左闭右开，
 * `end` 传 `Infinity` 表示不设上界。起点解析不了的桶直接丢弃。
 */
export function filterUsage(buckets: readonly TokenBucket[], vendor: string, start: number, end: number): TokenBucket[] {
  return buckets.filter((bucket) => {
    const at = Date.parse(bucket.start);
    return (vendor === "all" || bucket.vendor === vendor) && at >= start && at < end;
  });
}

/** 四项已由采集层归一为互斥计数，缓存只加一次。 */
export function sumTokens(buckets: readonly Pick<TokenBucket, (typeof tokenFields)[number]>[]): TokenTotals {
  const sum: TokenTotals = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 };
  for (const bucket of buckets) for (const field of tokenFields) sum[field] += bucket[field];
  sum.total = tokenFields.reduce((total, field) => total + sum[field], 0);
  return sum;
}
