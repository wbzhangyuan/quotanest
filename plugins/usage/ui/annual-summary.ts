import type { AnnualUsageSummary } from "$protocol/AnnualUsageSummary";
import catalog from "../../../packages/plugin-ui/src/lib/model-pricing.json";
import { modelPrice } from "../../../packages/plugin-ui/src/lib/usage-metrics";
import { sourceName } from "../../../packages/plugin-ui/src/lib/dashboard";

export interface AnnualBadge {
  icon: "star" | "diamond" | "moon" | "bolt" | "triangle";
  text: string;
}

export interface AnnualVendorBar {
  vendor: string;
  name: string;
  color: string;
  totalTokens: number;
  sharePct: number;
}

export interface AnnualModelShare {
  name: string;
  totalTokens: number;
  sharePct: number;
  color: string;
}

export interface AnnualMonthlyModelSegment {
  name: string;
  sharePct: number;
  color: string;
}

export interface AnnualMonthlyEvolution {
  month: number;
  label: string;
  active: boolean;
  topModel: string | null;
  topModelColor: string;
  topModelSharePct: number;
  segments: AnnualMonthlyModelSegment[];
  hoverSummary: string;
}

export interface AnnualHeatmapCell {
  day: string;
  totalTokens: number;
  level: 0 | 1 | 2 | 3 | 4 | 5;
  outside: boolean;
}

export interface AnnualCardModel {
  year: number;
  nextYear: number;
  handle: string;
  serialTag: string;
  dateRangeLabel: string;
  personaTitle: string;
  sealSubtitle: string;
  badges: AnnualBadge[];
  heroNumber: string;
  heroUnit: string;
  funComparison: string;
  inputLabel: string;
  outputLabel: string;
  cacheReadLabel: string;
  cacheWriteLabel: string;
  breakdownShares: {
    input: number;
    cacheRead: number;
    output: number;
    cacheWrite: number;
  };
  pricingVersion: string;
  estimatedCostLabel: string;
  cacheHitRatePct: string;
  cacheSavedLabel: string;
  hasUnpricedModels: boolean;
  activeDays: number;
  longestStreakDays: number;
  firstDayLabel: string;
  sessionCountLabel: string;
  turnCountLabel: string;
  avgTurnsPerSessionLabel: string;
  allNighterCount: number;
  longestLateNightStreak: number;
  lateNightShareLabel: string;
  peakHourLabel: string;
  hourlyNormalized: number[];
  peakHourIndex: number;
  longestFocusValue: string;
  longestFocusUnit: string;
  longestFocusWindowLabel: string;
  peakDayTokensLabel: string;
  vendors: AnnualVendorBar[];
  topModels: string[];
  modelShares: AnnualModelShare[];
  monthlyEvolution: AnnualMonthlyEvolution[];
  heatmapTitle: string;
  heatmapWeeks: number;
  heatmapCells: AnnualHeatmapCell[];
  quoteLine1: string;
  quoteLine2: string;
  footerMeta: string;
  isEmpty: boolean;
}

const VENDOR_PALETTE: Record<string, string> = {
  codex: "#5b8ef4",
  antigravity: "#38bdf8",
  claude: "#f59e56",
  "gemini-app": "#60a5fa",
  gemini: "#60a5fa",
  "google-ai-ultra": "#a78bfa",
  cursor: "#a78bfa",
  copilot: "#818cf8",
  opencode: "#2dd4bf",
  pi: "#fb923c",
  deepseek: "#9b72f2",
  kimi: "#f472b6",
};

const FALLBACK_COLORS = ["#5b8ef4", "#38bdf8", "#f59e56", "#34d399", "#a78bfa", "#f472b6"];

export function formatZhCompact(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  if (value >= 1e8) {
    const yi = value / 1e8;
    return `${yi >= 100 ? Math.round(yi).toLocaleString("en-US") : yi.toFixed(1)} 亿`;
  }
  if (value >= 1e4) {
    const wan = value / 1e4;
    return `${wan >= 100 ? Math.round(wan).toLocaleString("en-US") : wan.toFixed(1)} 万`;
  }
  return Math.round(value).toLocaleString("en-US");
}

export function formatZhPart(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "0";
  if (value >= 1e8) return `${(value / 1e8).toFixed(1)} 亿`;
  if (value >= 1e4) return `${(value / 1e4).toFixed(1)} 万`;
  return Math.round(value).toLocaleString("en-US");
}

export function formatHeroToken(value: number): { number: string; unit: string } {
  if (!Number.isFinite(value) || value <= 0) return { number: "0", unit: "Token" };
  if (value >= 1e8) {
    const yi = value / 1e8;
    return {
      number: yi >= 100 ? Math.round(yi).toLocaleString("en-US") : yi.toFixed(1),
      unit: "亿 Token",
    };
  }
  if (value >= 1e4) {
    const wan = value / 1e4;
    return {
      number: wan >= 100 ? Math.round(wan).toLocaleString("en-US") : wan.toFixed(1),
      unit: "万 Token",
    };
  }
  return { number: Math.round(value).toLocaleString("en-US"), unit: "Token" };
}

function intToZh(num: number): string {
  const digits = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
  const units = ["", "十", "百", "千"];
  if (num <= 0) return "零";
  if (num >= 10000) {
    const wan = Math.floor(num / 10000);
    const rest = num % 10000;
    if (rest === 0) return `${intToZh(wan)}万`;
    return `${intToZh(wan)}万${rest < 1000 ? "零" : ""}${intToZh(rest)}`;
  }
  const str = String(num);
  let out = "";
  let zero = false;
  for (let i = 0; i < str.length; i++) {
    const d = Number(str[i]);
    const pos = str.length - 1 - i;
    if (d === 0) {
      zero = true;
    } else {
      if (zero) {
        out += "零";
        zero = false;
      }
      if (!(d === 1 && pos === 1 && out === "")) {
        out += digits[d];
      }
      out += units[pos];
    }
  }
  return out;
}

export function tokensToZhWords(total: number): string {
  if (total <= 0) return "零";
  if (total >= 1e8) {
    const yi = Math.round(total / 1e8);
    return `${intToZh(Math.max(1, yi))}亿`;
  }
  if (total >= 1e4) {
    const wan = Math.round(total / 1e4);
    return `${intToZh(Math.max(1, wan))}万`;
  }
  return `${Math.round(total).toLocaleString("en-US")}`;
}

export function formatModelDisplayName(raw: string): string {
  const cleaned = raw.trim().split("/").at(-1)?.split(":")[0] ?? raw.trim();
  if (!cleaned) return raw;
  const lower = cleaned.toLowerCase();
  if (lower.startsWith("gpt-")) {
    return cleaned
      .replace(/^gpt-/i, "GPT-")
      .replace(/-sol\b/i, " Sol")
      .replace(/-astra\b/i, " Astra")
      .replace(/-terra\b/i, " Terra")
      .replace(/-luna\b/i, " Luna")
      .replace(/-codex\b/i, " Codex")
      .replace(/-mini\b/i, " Mini")
      .replace(/-nano\b/i, " Nano")
      .replace(/-pro\b/i, " Pro")
      .replace(/-(?:high|medium|low|xhigh)$/i, "");
  }
  if (lower.startsWith("claude-")) {
    const parts = cleaned
      .replace(/^claude-/i, "")
      .replace(/-(?:high|medium|low|xhigh)$/i, "")
      .replace(/-\d{8}$/, "")
      .split("-");
    const titled = parts.map(p => (p.length && /^[a-z]/.test(p) ? p[0].toUpperCase() + p.slice(1) : p));
    return `Claude ${titled.join(" ")}`;
  }
  if (lower.startsWith("gemini-")) {
    return cleaned
      .replace(/^gemini-/i, "Gemini ")
      .replace(/-(?:high|medium|low|xhigh)$/i, "")
      .replace(/-tiered$/i, "")
      .replace(/-/g, " ")
      .replace(/\b([a-z])/g, s => s.toUpperCase());
  }
  return cleaned;
}

function formatClubBadge(total: number): string {
  const tiers: [number, string][] = [
    [1_000_000_000_000, "1T+ 俱乐部"],
    [500_000_000_000, "500B+ 俱乐部"],
    [200_000_000_000, "200B+ 俱乐部"],
    [100_000_000_000, "100B+ 俱乐部"],
    [50_000_000_000, "50B+ 俱乐部"],
    [10_000_000_000, "10B+ 俱乐部"],
    [1_000_000_000, "1B+ 俱乐部"],
    [100_000_000, "100M+ 俱乐部"],
    [10_000_000, "10M+ 俱乐部"],
    [1_000_000, "1M+ 俱乐部"],
  ];
  for (const [threshold, label] of tiers) {
    if (total >= threshold) return label;
  }
  return total > 0 ? "启程探索者" : "待启程";
}

function formatUsdWhole(value: number): string {
  if (!Number.isFinite(value) || value <= 0) return "$0";
  if (value >= 10) return `$${Math.round(value).toLocaleString("en-US")}`;
  return `$${value.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

function formatFocusWindow(startIso: string | null, endIso: string | null, timeZone: string): string {
  if (!startIso || !endIso) return "暂无连续专注记录";
  const start = new Date(startIso);
  const end = new Date(endIso);
  if (!Number.isFinite(+start) || !Number.isFinite(+end)) return "暂无连续专注记录";
  try {
    const fmt = new Intl.DateTimeFormat("en-US", {
      timeZone: timeZone && timeZone !== "Local" ? timeZone : undefined,
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hourCycle: "h23",
    });
    const parts = (d: Date) => {
      const map = new Map(fmt.formatToParts(d).map(p => [p.type, p.value]));
      return {
        md: `${map.get("month")}.${map.get("day")}`,
        hm: `${map.get("hour")}:${map.get("minute")}`,
      };
    };
    const a = parts(start);
    const b = parts(end);
    return `${a.md} ${a.hm}–${b.hm}`;
  } catch {
    return `${startIso.slice(5, 10).replace("-", ".")} ${startIso.slice(11, 16)}–${endIso.slice(11, 16)}`;
  }
}

function addDaysUtc(day: string, delta: number): string {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(Date.UTC(y, m - 1, d + delta)).toISOString().slice(0, 10);
}

function weekdayMon0(day: string): number {
  const [y, m, d] = day.split("-").map(Number);
  return (new Date(Date.UTC(y, m - 1, d)).getUTCDay() + 6) % 7;
}

function buildHeatmap(summary: AnnualUsageSummary): {
  cells: AnnualHeatmapCell[];
  weeks: number;
  title: string;
} {
  const map = new Map(summary.daily.map(item => [item.day, item.totalTokens]));
  if (!summary.firstDay || !summary.lastDay) {
    const emptyCells: AnnualHeatmapCell[] = Array.from({ length: 12 * 7 }, () => ({
      day: "",
      totalTokens: 0,
      level: 0,
      outside: true,
    }));
    return {
      cells: emptyCells,
      weeks: 12,
      title: `${summary.year} 全年 Token 点阵年历（暂无活跃记录）`,
    };
  }

  const startMonday = addDaysUtc(summary.firstDay, -weekdayMon0(summary.firstDay));
  const endSunday = addDaysUtc(summary.lastDay, 6 - weekdayMon0(summary.lastDay));
  const totalDays =
    Math.round((Date.parse(`${endSunday}T00:00:00Z`) - Date.parse(`${startMonday}T00:00:00Z`)) / 86_400_000) + 1;
  const weeks = Math.max(1, Math.ceil(totalDays / 7));

  const positives = summary.daily
    .map(item => item.totalTokens)
    .filter(v => v > 0)
    .sort((a, b) => a - b);
  const p92 = positives.length ? positives[Math.min(positives.length - 1, Math.floor(positives.length * 0.92))] : 1;
  const peakThreshold = summary.peakDayTokens > 0 ? summary.peakDayTokens * 0.85 : Number.POSITIVE_INFINITY;

  const cells: AnnualHeatmapCell[] = [];
  for (let i = 0; i < weeks * 7; i++) {
    const day = addDaysUtc(startMonday, i);
    const outside = day < summary.firstDay || day > summary.lastDay;
    const val = outside ? 0 : (map.get(day) ?? 0);
    let level: 0 | 1 | 2 | 3 | 4 | 5 = 0;
    if (!outside && val > 0) {
      if (day === summary.peakDay || (summary.peakDayTokens > 0 && val >= peakThreshold)) {
        level = 5;
      } else {
        const ratio = Math.min(1, Math.pow(val / Math.max(1, p92), 0.62));
        level = (Math.min(4, Math.max(1, Math.ceil(ratio * 4))) as 1 | 2 | 3 | 4);
      }
    }
    cells.push({ day, totalTokens: val, level, outside });
  }

  const startLabel = summary.firstDay.slice(5).replace("-", ".");
  const endLabel = summary.lastDay.slice(5).replace("-", ".");
  return {
    cells,
    weeks,
    title: `${summary.year} 全年 Token 点阵年历（${startLabel} — ${endLabel} · ${weeks} 周）`,
  };
}

export function buildAnnualCardModel(
  summary: AnnualUsageSummary,
  rawHandle: string,
): AnnualCardModel {
  const handle = rawHandle.trim().toUpperCase();
  const serialDate = (summary.lastDay ?? `${summary.year}-12-31`).replaceAll("-", "");
  const serialTag = handle ? `${handle} #${serialDate}` : `#${serialDate}`;
  const isEmpty = summary.totalTokens <= 0;

  const hero = formatHeroToken(summary.totalTokens);

  // 趣味换算：约 75 万 Token ≈ 一套《三体》全三册，约 265 Token ≈ 1 行代码（含上下文）
  const threeBodySets = summary.totalTokens / 750_000;
  const codeLines = summary.totalTokens / 265;
  const funComparison = isEmpty
    ? "等待本年度首条 Token 记录入账"
    : `≈ ${formatZhCompact(threeBodySets)}本《三体》全三册 · 约 ${formatZhCompact(codeLines)}行代码量级`;

  const totalForBar = Math.max(
    1,
    summary.input + summary.cacheRead + summary.output + summary.cacheWrite,
  );
  const breakdownShares = {
    input: (summary.input / totalForBar) * 100,
    cacheRead: (summary.cacheRead / totalForBar) * 100,
    output: (summary.output / totalForBar) * 100,
    cacheWrite: (summary.cacheWrite / totalForBar) * 100,
  };

  // 等效 API 估值与估算缓存节省（严格复用 model-pricing.json 口径）
  let costUsd = 0;
  let savedUsd = 0;
  let pricedTokens = 0;
  let unpricedTokens = 0;
  for (const item of summary.models) {
    if (item.totalTokens <= 0) continue;
    const price = modelPrice(item.model);
    if (!price) {
      unpricedTokens += item.totalTokens;
      continue;
    }
    pricedTokens += item.totalTokens;
    costUsd +=
      (item.input * price[0] +
        item.output * price[1] +
        item.cacheRead * price[2] +
        item.cacheWrite * price[3]) /
      1_000_000;
    savedUsd += (item.cacheRead * Math.max(0, price[0] - price[2])) / 1_000_000;
  }

  const cacheDenom = summary.input + summary.cacheRead + summary.cacheWrite;
  const hitRate = cacheDenom > 0 ? (summary.cacheRead / cacheDenom) * 100 : 0;
  const hitRateText = `${hitRate.toFixed(1)}%`;

  // 称号与圆章
  const scaleTitle =
    summary.totalTokens >= 10_000_000_000
      ? "百亿 Token"
      : summary.totalTokens >= 1_000_000_000
        ? "十亿 Token"
        : summary.totalTokens >= 100_000_000
          ? "亿级 Token"
          : summary.totalTokens >= 10_000_000
            ? "千万 Token"
            : "AI 协作者";
  let personaRole = "造物者";
  let sealSubtitle = "专注造物";
  if (summary.lateNightSharePct >= 12 || summary.allNighterCount >= 1) {
    personaRole = "守夜人";
    sealSubtitle = "守夜造物";
  } else if (summary.peakHour !== null && summary.peakHour >= 5 && summary.peakHour <= 9) {
    personaRole = "晨光行者";
    sealSubtitle = "晨光造物";
  } else if (summary.longestStreakDays >= 60) {
    personaRole = "长跑者";
    sealSubtitle = "长跑造物";
  }

  const peakMd = summary.peakDay ? summary.peakDay.slice(5).replace("-", ".") : "--.--";
  const nightBadgeText =
    summary.allNighterCount > 0
      ? `通宵硬仗 ×${summary.allNighterCount} · 连熬 ${summary.longestLateNightStreak} 夜`
      : summary.longestLateNightStreak > 0
        ? `深夜同行 · 连熬 ${summary.longestLateNightStreak} 夜`
        : "作息规律 · 零通宵";

  const badges: AnnualBadge[] = [
    { icon: "star", text: formatClubBadge(summary.totalTokens) },
    {
      icon: "diamond",
      text:
        summary.longestStreakDays >= 7
          ? `${summary.longestStreakDays} 天长跑不断档`
          : `并肩活跃 ${summary.activeDays} 天`,
    },
    { icon: "moon", text: nightBadgeText },
    { icon: "bolt", text: `缓存命中 ${hitRateText}` },
    {
      icon: "triangle",
      text:
        summary.peakDay && summary.peakDayTokens > 0
          ? `${peakMd} 巅峰日 ${formatZhPart(summary.peakDayTokens)}`
          : "等待巅峰日诞生",
    },
  ];

  const avgTurns = summary.sessionCount > 0 ? summary.turnCount / summary.sessionCount : 0;

  const hourly = summary.hourlyTokens.length === 24 ? summary.hourlyTokens : new Array<number>(24).fill(0);
  const maxHourVal = Math.max(1, ...hourly);
  const hourlyNormalized = hourly.map(v => v / maxHourVal);
  const peakHourIndex = summary.peakHour ?? 0;

  let longestFocusValue = "0";
  let longestFocusUnit = "小时";
  if (summary.longestFocusMinutes >= 60) {
    const hrs = summary.longestFocusMinutes / 60;
    longestFocusValue = hrs >= 10 ? String(Math.round(hrs)) : hrs.toFixed(1);
    longestFocusUnit = "小时";
  } else if (summary.longestFocusMinutes > 0) {
    longestFocusValue = String(summary.longestFocusMinutes);
    longestFocusUnit = "分钟";
  }

  const vendorTotal = Math.max(1, summary.vendors.reduce((acc, v) => acc + v.totalTokens, 0));
  const visible = summary.vendors.length <= 4 ? summary.vendors : [
    ...summary.vendors.slice(0, 3),
    { vendor: "other", totalTokens: summary.vendors.slice(3).reduce((sum, item) => sum + item.totalTokens, 0) },
  ];
  // 取整后的余数按小数部分分配，保证合计恰为 100%。
  const shares = visible.map(v => v.totalTokens * 100 / vendorTotal);
  const rounded = shares.map(Math.floor);
  const remaining = shares.some(value => value > 0) ? 100 - rounded.reduce((sum, value) => sum + value, 0) : 0;
  shares.map((v, i) => ({ i, fraction: v - rounded[i] }))
    .sort((a, b) => b.fraction - a.fraction).slice(0, remaining)
    .forEach(({ i }) => rounded[i]++);
  const vendors: AnnualVendorBar[] = visible.map((item, idx) => ({
    vendor: item.vendor,
    name: item.vendor === "other" ? "其他" : sourceName(item.vendor),
    color: VENDOR_PALETTE[item.vendor] ?? FALLBACK_COLORS[idx % FALLBACK_COLORS.length],
    totalTokens: item.totalTokens,
    sharePct: rounded[idx],
  }));

  // 合并同名模型（含不同思考档位与跨 vendor 同名模型），生成 Top 3 名称与环形图占比（Top 9 + 其他）
  const modelTotals = new Map<string, number>();
  for (const item of summary.models) {
    if (item.totalTokens <= 0) continue;
    const display = formatModelDisplayName(item.model);
    modelTotals.set(display, (modelTotals.get(display) ?? 0) + item.totalTokens);
  }
  const sortedModels = [...modelTotals.entries()].sort(
    (a, b) => b[1] - a[1] || a[0].localeCompare(b[0]),
  );
  const topModels = sortedModels.slice(0, 3).map(([name]) => name);

  const MODEL_RING_COLORS = [
    "#e6c27a",
    "#5b8ef4",
    "#34d399",
    "#f59e56",
    "#a78bfa",
    "#38bdf8",
    "#f472b6",
    "#a3e635",
    "#fb7185",
  ];
  const modelSum = Math.max(1, sortedModels.reduce((acc, [, v]) => acc + v, 0));
  const modelShares: AnnualModelShare[] = [];
  if (sortedModels.length > 0) {
    const head = sortedModels.slice(0, 9);
    const tail = sortedModels.slice(9);
    head.forEach(([name, totalTokens], idx) => {
      modelShares.push({
        name,
        totalTokens,
        sharePct: Number(((totalTokens / modelSum) * 100).toFixed(1)),
        color: MODEL_RING_COLORS[idx % MODEL_RING_COLORS.length],
      });
    });
    const otherTokens = tail.reduce((acc, [, v]) => acc + v, 0);
    if (otherTokens > 0) {
      modelShares.push({
        name: "其他模型",
        totalTokens: otherTokens,
        sharePct: Number(((otherTokens / modelSum) * 100).toFixed(1)),
        color: "#6b655c",
      });
    }
  }

  // 为每个模型建立与年度环形图一致的稳定配色，并计算 1–12 月各月模型用量比例演进
  const EXTRA_MONTH_COLORS = ["#2dd4bf", "#facc15", "#c084fc", "#818cf8", "#fb923c", "#60a5fa", "#4ade80"];
  const modelColorMap = new Map<string, string>();
  sortedModels.forEach(([name], idx) => {
    const color =
      idx < MODEL_RING_COLORS.length
        ? MODEL_RING_COLORS[idx]
        : EXTRA_MONTH_COLORS[(idx - MODEL_RING_COLORS.length) % EXTRA_MONTH_COLORS.length];
    modelColorMap.set(name, color);
  });
  const resolveModelColor = (name: string): string => {
    const existing = modelColorMap.get(name);
    if (existing) return existing;
    const nextColor = EXTRA_MONTH_COLORS[modelColorMap.size % EXTRA_MONTH_COLORS.length];
    modelColorMap.set(name, nextColor);
    return nextColor;
  };

  const byMonth = new Map<number, Map<string, number>>();
  for (const row of summary.monthlyModels ?? []) {
    if (row.totalTokens <= 0 || row.month < 1 || row.month > 12) continue;
    const display = formatModelDisplayName(row.model);
    let bucket = byMonth.get(row.month);
    if (!bucket) {
      bucket = new Map<string, number>();
      byMonth.set(row.month, bucket);
    }
    bucket.set(display, (bucket.get(display) ?? 0) + row.totalTokens);
  }

  const monthlyEvolution: AnnualMonthlyEvolution[] = Array.from({ length: 12 }, (_, idx) => {
    const month = idx + 1;
    const label = `${month}月`;
    const bucket = byMonth.get(month);
    if (!bucket || bucket.size === 0) {
      return {
        month,
        label,
        active: false,
        topModel: null,
        topModelColor: "#6b655c",
        topModelSharePct: 0,
        segments: [],
        hoverSummary: `${label}：暂无记录`,
      };
    }
    const items = [...bucket.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
    const monthSum = Math.max(1, items.reduce((acc, [, v]) => acc + v, 0));
    const head = items.slice(0, 4);
    const tail = items.slice(4);
    const segments: AnnualMonthlyModelSegment[] = head.map(([name, tokens]) => ({
      name,
      sharePct: Number(((tokens / monthSum) * 100).toFixed(1)),
      color: resolveModelColor(name),
    }));
    const otherMonthTokens = tail.reduce((acc, [, v]) => acc + v, 0);
    if (otherMonthTokens > 0) {
      segments.push({
        name: "其他",
        sharePct: Number(((otherMonthTokens / monthSum) * 100).toFixed(1)),
        color: "#6b655c",
      });
    }
    const top = segments[0];
    const topDetail = segments
      .slice(0, 3)
      .filter(s => s.sharePct >= 0.5)
      .map(s => `${s.name} ${Math.round(s.sharePct)}%`)
      .join(" · ");
    return {
      month,
      label,
      active: true,
      topModel: top.name,
      topModelColor: top.color,
      topModelSharePct: Math.round(top.sharePct),
      segments,
      hoverSummary: `${label}：${topDetail}`,
    };
  });

  const heatmap = buildHeatmap(summary);

  const dateRangeLabel =
    summary.firstDay && summary.lastDay
      ? `${summary.firstDay.replaceAll("-", ".")} — ${summary.lastDay.replaceAll("-", ".")}`
      : `${summary.year}.01.01 — ${summary.year}.12.31`;

  const zhTotal = tokensToZhWords(summary.totalTokens);
  const quoteLine1 = isEmpty
    ? `“${summary.year} 年的账本正静候第一缕火光，记录下每一次灵感与代码。`
    : `“${zhTotal} Token 陪你走过长夜，把念头落成了代码与作品。`;
  const quoteLine2 = `${summary.year + 1}，愿这份专注继续带你去更远的地方。”`;

  return {
    year: summary.year,
    nextYear: summary.year + 1,
    handle: handle || "QUOTANEST",
    serialTag,
    dateRangeLabel,
    personaTitle: `${scaleTitle} · ${personaRole}`,
    sealSubtitle,
    badges,
    heroNumber: hero.number,
    heroUnit: hero.unit,
    funComparison,
    inputLabel: formatZhPart(summary.input),
    outputLabel: formatZhPart(summary.output),
    cacheReadLabel: formatZhPart(summary.cacheRead),
    cacheWriteLabel: formatZhPart(summary.cacheWrite),
    breakdownShares,
    pricingVersion: catalog.version,
    estimatedCostLabel: pricedTokens > 0 ? formatUsdWhole(costUsd) : unpricedTokens > 0 ? "未定价" : "$0",
    cacheHitRatePct: hitRateText,
    cacheSavedLabel: pricedTokens > 0 ? `≈ ${formatUsdWhole(savedUsd)}` : "—",
    hasUnpricedModels: unpricedTokens > 0 && pricedTokens > 0,
    activeDays: summary.activeDays,
    longestStreakDays: summary.longestStreakDays,
    firstDayLabel: summary.firstDay ?? "—",
    sessionCountLabel: summary.sessionCount.toLocaleString("en-US"),
    turnCountLabel: summary.turnCount.toLocaleString("en-US"),
    avgTurnsPerSessionLabel: avgTurns > 0 ? avgTurns.toFixed(1) : "0.0",
    allNighterCount: summary.allNighterCount,
    longestLateNightStreak: summary.longestLateNightStreak,
    lateNightShareLabel: `${summary.lateNightSharePct.toFixed(1)}%`,
    peakHourLabel: summary.peakHour !== null ? `${String(summary.peakHour).padStart(2, "0")}:00` : "—",
    hourlyNormalized,
    peakHourIndex,
    longestFocusValue,
    longestFocusUnit,
    longestFocusWindowLabel: formatFocusWindow(
      summary.longestFocusStart,
      summary.longestFocusEnd,
      summary.timeZone,
    ),
    peakDayTokensLabel: summary.peakDayTokens > 0 ? `${formatZhPart(summary.peakDayTokens)} Token` : "暂无记录",
    vendors,
    topModels,
    modelShares,
    monthlyEvolution,
    heatmapTitle: heatmap.title,
    heatmapWeeks: heatmap.weeks,
    heatmapCells: heatmap.cells,
    quoteLine1,
    quoteLine2,
    footerMeta: "由 QuotaNest 本地隐私统计生成",
    isEmpty,
  };
}
