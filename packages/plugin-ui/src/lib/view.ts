// 弹窗的数据整形：报告与控制面状态 → 屏幕上的字符串与数字。
//
// 这里全是纯函数，一个都不读时钟、不碰 DOM、不调 IPC——「现在几点」一律由调用方
// 经 `now` 参数传进来，否则测不了跨时区与边界。判定规则本身仍然属于 core：
// 阈值表来自 `status.runtime.quotaThresholds`，前端不另写常量。

import type { AccountInfo } from "$protocol/AccountInfo";
import type { AgentStatus } from "$protocol/AgentStatus";
import type { QuotaWindow } from "$protocol/QuotaWindow";
import type { TokenBucket } from "$protocol/TokenBucket";
import { filterUsage, sumTokens } from "./tokens";
import { calendarParts, startOfLocalDay, type AppTimeZone } from "./time-zone";
export { startOfLocalDay } from "./time-zone";

/** 模型已用占比拆分的 `modelFamily` 前缀（与 core 保持一致）。 */
export const USAGE_SHARE_MODEL_FAMILY_PREFIX = "usage-share:";

/** Google AI Ultra 第三方共享池中文说明。 */
export const GOOGLE_AI_ULTRA_POOL_NOTE =
  "第三方应用（Pi 等）独立月度共享池，不影响 Antigravity / Gemini App";

/** 判断一个额度窗口是否为模型已用占比拆分（而非独立上限）。 */
export function isUsageShareWindow(quota: Pick<QuotaWindow, "modelFamily">): boolean {
  return Boolean(quota.modelFamily?.startsWith(USAGE_SHARE_MODEL_FAMILY_PREFIX));
}

/** 百分比保留 1 位小数并夹紧在 0..100；NaN 视为 0。 */
export function pctOneDecimal(value: number): number {
  if (!Number.isFinite(value)) {
    return 0;
  }
  const clamped = Math.min(100, Math.max(0, value));
  const rounded = Math.round(clamped * 10) / 10;
  return Object.is(rounded, -0) ? 0 : rounded;
}

/** 格式化保留 1 位小数的百分比字符串（不含 `%`）。 */
export function formatPctOneDecimal(value: number): string {
  return pctOneDecimal(value).toFixed(1);
}

/** 从 `remainingPct` 反算已用百分比（`100 - remainingPct`），保留 1 位小数并夹紧 `[0, 100]`。 */
export function usageSharePercent(remainingPct: number): number {
  if (!Number.isFinite(remainingPct)) {
    return 0;
  }
  return pctOneDecimal(100 - remainingPct);
}

/** 将模型已用占比拆分按已用占比降序排列（同值按标签字典序）。 */
export function sortUsageShareWindows(quotas: readonly QuotaWindow[]): QuotaWindow[] {
  return [...quotas].sort(
    (a, b) =>
      usageSharePercent(b.remainingPct) - usageSharePercent(a.remainingPct) ||
      a.label.localeCompare(b.label),
  );
}

/** 额度行的着色档位：正常、偏低、已用尽。 */
export type QuotaLevel = "ok" | "low" | "empty";

/**
 * 某个 vendor 今天的 token 总数：起点落在**应用时区**今天零点之后的桶，
 * 四个计数全加起来。报告默认覆盖 24 小时，回拨日可能覆盖不全。
 *
 * 零点按所选地区时区的日历计算，默认跟随系统。
 */
export function todayTokens(
  buckets: readonly TokenBucket[],
  vendor: string,
  now: Date,
  timeZone: AppTimeZone = null,
): number {
  // 过滤与求和只在 tokens.ts 一份；这里只定义「今日」：应用时区零点为下界，不设上界。
  return sumTokens(filterUsage(buckets, vendor, startOfLocalDay(now, 0, timeZone).getTime(), Infinity)).total;
}

/**
 * 读数是否过期：距 `observedAt` 超过 `staleAfterSeconds`。阈值来自
 * `status.runtime.staleAfterSeconds`，前端不写常量；还没拿到状态时不判过期。
 */
export function isStale(
  observedAt: string | null | undefined,
  now: Date,
  staleAfterSeconds: number | undefined,
): boolean {
  if (staleAfterSeconds === undefined || observedAt === null || observedAt === undefined) {
    return false;
  }
  const at = Date.parse(observedAt);
  if (Number.isNaN(at)) {
    return false;
  }
  return now.getTime() - at > staleAfterSeconds * 1000;
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/**
 * 重置时间文案：
 * 空 → 「重置时间未知」；不足 1 分钟（含已过期）→ 「即将重置」；
 * < 1 小时 → 「N 分钟后重置」；< 24 小时 → 「N 小时后重置」；否则 → 应用时区的具体日期，跨年带年份。
 *
 * 分钟与小时都向下取整：剩 59 分 50 秒写「59 分钟后」，不四舍五入成「60 分钟后」
 * 那种跨不过 1 小时分支的怪数字。
 */
export function resetLabel(resetAt: string | null | undefined, now: Date, timeZone: AppTimeZone = null): string {
  if (resetAt === null || resetAt === undefined || resetAt === "") {
    return "重置时间未知";
  }
  const at = Date.parse(resetAt);
  if (Number.isNaN(at)) {
    return "重置时间未知";
  }
  const diff = at - now.getTime();
  if (diff < MINUTE) {
    // 过期读数照样保留（窗口过期不代表已重置），所以负数也走这一支。
    return "即将重置";
  }
  if (diff < HOUR) {
    return `${Math.floor(diff / MINUTE)} 分钟后重置`;
  }
  if (diff < DAY) {
    return `${Math.floor(diff / HOUR)} 小时后重置`;
  }
  const reset = calendarParts(new Date(at), timeZone);
  const year = reset.year === calendarParts(now, timeZone).year ? "" : `${reset.year}年`;
  return `${year}${reset.month}月${reset.day}日重置`;
}

/**
 * 含本地时间与倒计时的详细重置文案，用于月度共享池展示与悬浮提示。
 */
export function resetDetailLabel(
  resetAt: string | null | undefined,
  now: Date,
  timeZone: AppTimeZone = null,
): string {
  if (resetAt === null || resetAt === undefined || resetAt === "") {
    return "重置时间未知";
  }
  const at = Date.parse(resetAt);
  if (Number.isNaN(at)) {
    return "重置时间未知";
  }
  const diff = at - now.getTime();
  if (diff < MINUTE) {
    return "即将重置";
  }
  const reset = calendarParts(new Date(at), timeZone);
  const year = reset.year === calendarParts(now, timeZone).year ? "" : `${reset.year}年`;
  const clock = `${pad2(reset.hour)}:${pad2(reset.minute)}`;
  if (diff < HOUR) {
    return `${clock} 重置（${Math.floor(diff / MINUTE)} 分钟后）`;
  }
  if (diff < DAY) {
    return `${clock} 重置（${Math.floor(diff / HOUR)} 小时后）`;
  }
  const days = Math.floor(diff / DAY);
  return `${year}${reset.month}月${reset.day}日 ${clock} 重置（${days} 天后）`;
}

/**
 * 账号文案：该 vendor 里 `isCurrent` 的账号，先 email、缺则 plan、再缺不显示。
 * 没有当前账号时返回 `null`，调用方不画这一格。
 */
export function accountLabel(
  accounts: readonly AccountInfo[],
  vendor: string,
): string | null {
  const current = accounts.find((it) => it.vendor === vendor && it.isCurrent);
  if (!current) {
    return null;
  }
  return trimmed(current.email) ?? trimmed(current.plan);
}

function trimmed(value: string | null): string | null {
  if (value === null) {
    return null;
  }
  const text = value.trim();
  return text === "" ? null : text;
}

/**
 * 是否「额度偏低」：剩余百分比 ≤ 最大非零阈值。阈值表全是 0、负数或空表时恒为 `false`
 * ——没有阈值就没有告警，不拿 0 当阈值把满格也算进去。已用尽也算偏低。
 */
export function isLow(remainingPct: number, thresholds: readonly number[]): boolean {
  const threshold = Math.max(0, ...thresholds);
  if (threshold <= 0) {
    return false;
  }
  return remainingPct <= threshold;
}

/** 着色档位：`<= 0` 已用尽，其次偏低，再其次正常。 */
export function quotaLevel(remainingPct: number, thresholds: readonly number[]): QuotaLevel {
  if (remainingPct <= 0) {
    return "empty";
  }
  return isLow(remainingPct, thresholds) ? "low" : "ok";
}

/** 额度行右侧文案：已用尽写死，偏低加前缀，正常就是重置文案本身。 */
export function quotaHint(level: QuotaLevel, reset: string): string {
  if (level === "empty") {
    return "已用尽";
  }
  return level === "low" ? `额度偏低 · ${reset}` : reset;
}

/** 千分位。token 数是整数，从不四舍五入，这里只负责插逗号。 */
export function formatThousands(value: number): string {
  return Math.trunc(value).toLocaleString("en-US");
}

/** 进度条宽度用的百分比，取整并夹在 0..100。 */
export function pctInt(remainingPct: number): number {
  if (Number.isNaN(remainingPct)) {
    return 0;
  }
  return Math.min(100, Math.max(0, Math.round(remainingPct)));
}


/**
 * 「更新于 HH:mm」（应用时区时间），`seconds` 为 true 时带秒；
 * 没有报告或时间解析不了都写「等待首轮采集」——所有展示面共用这一句。
 */
export function updatedLabel(
  generatedAt: string | number | null | undefined,
  seconds = false,
  timeZone: AppTimeZone = null,
): string {
  const clock = clockLabel(generatedAt, seconds, timeZone);
  return clock === null ? "等待首轮采集" : `更新于 ${clock}`;
}

/**
 * 应用时区时钟 `HH:mm` 或 `HH:mm:ss`；输入可以是 ISO 字符串或毫秒 epoch。
 * 空值与解析失败返回 null，由调用方决定兜底文案。
 */
export function clockLabel(
  at: string | number | null | undefined,
  seconds = false,
  timeZone: AppTimeZone = null,
): string | null {
  if (at === null || at === undefined || at === "") {
    return null;
  }
  const ms = typeof at === "number" ? at : Date.parse(at);
  if (!Number.isFinite(ms)) {
    return null;
  }
  const local = calendarParts(new Date(ms), timeZone);
  const base = `${pad2(local.hour)}:${pad2(local.minute)}`;
  return seconds ? `${base}:${pad2(local.second)}` : base;
}

/**
 * vendor 的展示名，只从 `status.runtime.agents[].displayName` 来；
 * 状态里没有这个 vendor（例如只剩历史用量）时回退 vendor id。前端不写死厂商名。
 */
export function vendorName(agents: readonly AgentStatus[] | undefined, vendor: string): string {
  return agents?.find((agent) => agent.vendor === vendor)?.displayName ?? vendor;
}

function pad2(value: number): string {
  return value < 10 ? `0${value}` : `${value}`;
}
