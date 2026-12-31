// `view.ts` 的单测。时区由 vitest.config.ts 钉成 Asia/Shanghai（UTC+8），
// 「本地零点」「本地日期」这两条规则在别的时区跑结果会不一样，不钉就测不出真假。

import { describe, expect, it } from "vitest";

import type { AccountInfo } from "$protocol/AccountInfo";
import type { QuotaWindow } from "$protocol/QuotaWindow";
import type { TokenBucket } from "$protocol/TokenBucket";

import {
  GOOGLE_AI_ULTRA_POOL_NOTE,
  accountLabel,
  clockLabel,
  formatPctOneDecimal,
  formatThousands,
  isLow,
  isUsageShareWindow,
  pctInt,
  pctOneDecimal,
  quotaHint,
  quotaLevel,
  resetDetailLabel,
  resetLabel,
  sortUsageShareWindows,
  startOfLocalDay,
  todayTokens,
  updatedLabel,
  usageSharePercent,
  vendorName,
} from "./view";

/** 时区没钉住的话下面一半用例是假绿，先当场断言一次。 */
const FIXED_OFFSET = -480;

function quota(vendor: string, id: string): QuotaWindow {
  return {
    id,
    vendor,
    label: id,
    remainingPct: 50,
    observedAt: "2026-09-21T02:00:00.000000Z",
    resetAt: null,
    windowDurationSeconds: null,
    accountKey: null,
    modelFamily: null,
  };
}

function bucket(vendor: string, start: string, counts?: Partial<TokenBucket>): TokenBucket {
  return {
    start,
    vendor,
    model: "m",
    input: 1,
    output: 2,
    cacheRead: 3,
    cacheWrite: 4,
    ...counts,
  };
}

function account(vendor: string, fields: Partial<AccountInfo>): AccountInfo {
  return {
    vendor,
    key: "k",
    plan: null,
    email: null,
    observedAt: "2026-09-21T02:00:00.000000Z",
    isCurrent: true,
    ...fields,
  };
}

describe("时区前提", () => {
  it("测试进程跑在 UTC+8", () => {
    expect(new Date("2026-09-21T02:00:00Z").getTimezoneOffset()).toBe(FIXED_OFFSET);
  });
});

describe("todayTokens", () => {
  // 本地是 2026-09-21 10:00（UTC+8），本地零点 = 2026-09-20T16:00:00Z。
  const now = new Date("2026-09-21T02:00:00Z");

  it("按本地零点筛选，不是 UTC 零点", () => {
    const buckets = [
      // 本地 2026-09-21 01:30，算今日；UTC 日期却是 09-20，按 UTC 零点筛会漏掉。
      bucket("claude", "2026-09-20T17:30:00.000000Z"),
      // 本地 2026-09-20 23:30，算昨日。
      bucket("claude", "2026-09-20T15:30:00.000000Z"),
      // 本地 2026-09-21 08:30，算今日。
      bucket("claude", "2026-09-21T00:30:00.000000Z"),
    ];

    expect(todayTokens(buckets, "claude", now)).toBe(20);
  });

  it("恰好等于本地零点算今日，早一毫秒不算", () => {
    expect(todayTokens([bucket("claude", "2026-09-20T16:00:00.000Z")], "claude", now)).toBe(10);
    expect(todayTokens([bucket("claude", "2026-09-20T15:59:59.999Z")], "claude", now)).toBe(0);
  });

  it("只算本 vendor，四个计数全加，没有桶就是 0", () => {
    const buckets = [
      bucket("claude", "2026-09-21T00:30:00.000000Z", {
        input: 1000,
        output: 200,
        cacheRead: 30,
        cacheWrite: 4,
      }),
      bucket("codex", "2026-09-21T00:30:00.000000Z", { input: 999_999 }),
    ];

    expect(todayTokens(buckets, "claude", now)).toBe(1234);
    expect(todayTokens(buckets, "gemini", now)).toBe(0);
    expect(todayTokens([], "claude", now)).toBe(0);
  });
});

describe("resetLabel", () => {
  const now = new Date("2026-09-21T02:00:00Z");

  it("没有重置时间写「重置时间未知」", () => {
    expect(resetLabel(null, now)).toBe("重置时间未知");
    expect(resetLabel("", now)).toBe("重置时间未知");
    expect(resetLabel("不是时间", now)).toBe("重置时间未知");
  });

  it("不足一小时写分钟，向下取整", () => {
    expect(resetLabel("2026-09-21T02:48:00Z", now)).toBe("48 分钟后重置");
    expect(resetLabel("2026-09-21T02:59:50Z", now)).toBe("59 分钟后重置");
  });

  it("一小时到一天之间写小时，边界归小时一侧", () => {
    expect(resetLabel("2026-09-21T03:00:00Z", now)).toBe("1 小时后重置");
    expect(resetLabel("2026-09-22T01:59:59Z", now)).toBe("23 小时后重置");
  });

  it("满一天写本地具体日期，跨年包含年份", () => {
    expect(resetLabel("2026-09-22T02:00:00Z", now)).toBe("9月22日重置");
    // 2026-09-24T16:30Z = 本地 09-25 00:30，必须使用应用时区的日期。
    expect(resetLabel("2026-09-24T16:30:00Z", now)).toBe("9月25日重置");
    expect(resetLabel("2026-12-31T16:30:00Z", now)).toBe("2027年1月1日重置");
  });

  it("已过期或不足一分钟写「即将重置」", () => {
    expect(resetLabel("2026-09-21T02:00:30Z", now)).toBe("即将重置");
    expect(resetLabel("2026-09-21T01:00:00Z", now)).toBe("即将重置");
  });
});

describe("accountLabel", () => {
  it("优先 email", () => {
    const accounts = [account("claude", { email: "alice@example.com", plan: "max_5x" })];
    expect(accountLabel(accounts, "claude")).toBe("alice@example.com");
  });

  it("没有 email 退到 plan", () => {
    expect(accountLabel([account("claude", { plan: "max_5x" })], "claude")).toBe("max_5x");
    expect(accountLabel([account("claude", { email: "  ", plan: "pro" })], "claude")).toBe("pro");
  });

  it("两者都缺、或没有当前账号时不显示", () => {
    expect(accountLabel([account("claude", {})], "claude")).toBeNull();
    expect(accountLabel([account("claude", { email: "a@b.c", isCurrent: false })], "claude")).toBeNull();
    expect(accountLabel([account("codex", { email: "a@b.c" })], "claude")).toBeNull();
    expect(accountLabel([], "claude")).toBeNull();
  });
});

describe("isLow / quotaLevel", () => {
  const thresholds = [20, 5, 0];

  it("取最大非零阈值，等于阈值算偏低", () => {
    expect(isLow(20, thresholds)).toBe(true);
    expect(isLow(20.0001, thresholds)).toBe(false);
    expect(isLow(19.9, thresholds)).toBe(true);
    expect(isLow(100, thresholds)).toBe(false);
  });

  it("阈值表为空、全零或全负时不告警", () => {
    expect(isLow(0.5, [])).toBe(false);
    expect(isLow(0.5, [0])).toBe(false);
    expect(isLow(0.5, [-5, -10])).toBe(false);
  });

  it("档位：0 及以下已用尽，其余按阈值", () => {
    expect(quotaLevel(0, thresholds)).toBe("empty");
    expect(quotaLevel(-1, thresholds)).toBe("empty");
    expect(quotaLevel(0.4, thresholds)).toBe("low");
    expect(quotaLevel(68, thresholds)).toBe("ok");
  });

  it("右侧文案按档位加前缀", () => {
    expect(quotaHint("ok", "2 小时后重置")).toBe("2 小时后重置");
    expect(quotaHint("low", "48 分钟后重置")).toBe("额度偏低 · 48 分钟后重置");
    expect(quotaHint("empty", "重置时间未知")).toBe("已用尽");
  });
});

describe("formatThousands", () => {
  it("每三位一个逗号", () => {
    expect(formatThousands(0)).toBe("0");
    expect(formatThousands(999)).toBe("999");
    expect(formatThousands(1000)).toBe("1,000");
    expect(formatThousands(128_640)).toBe("128,640");
    expect(formatThousands(2_345_678)).toBe("2,345,678");
    expect(formatThousands(-1234)).toBe("-1,234");
  });
});

describe("pctInt / updatedLabel", () => {
  it("百分比取整并夹在 0..100", () => {
    expect(pctInt(42.5)).toBe(43);
    expect(pctInt(-3)).toBe(0);
    expect(pctInt(140)).toBe(100);
  });


  it("更新时间转本地，没有报告时等待首轮", () => {
    expect(updatedLabel("2026-09-21T06:32:00.000000Z")).toBe("更新于 14:32");
    expect(updatedLabel("2026-09-21T01:05:00.000000Z")).toBe("更新于 09:05");
    expect(updatedLabel(null)).toBe("等待首轮采集");
    expect(updatedLabel("")).toBe("等待首轮采集");
  });
});

describe("clockLabel / vendorName / startOfLocalDay（docs/12 第一批）", () => {
  it("更新时间可带秒，数字 epoch 与 ISO 字符串同一口径", () => {
    expect(updatedLabel("2026-09-21T01:05:07.000000Z", true)).toBe("更新于 09:05:07");
    expect(clockLabel(Date.UTC(2026, 8, 21, 1, 5, 7))).toBe("09:05");
    expect(clockLabel(Date.UTC(2026, 8, 21, 1, 5, 7), true)).toBe("09:05:07");
    expect(clockLabel("bad-date")).toBeNull();
    expect(clockLabel(null)).toBeNull();
    expect(updatedLabel("bad-date", true)).toBe("等待首轮采集");
  });

  it("厂商名只来自 status，缺失时回退 vendor id", () => {
    const agents = [
      { vendor: "claude", displayName: "Claude Code", detected: true },
      { vendor: "codex", displayName: "Codex", detected: false },
    ];
    expect(vendorName(agents, "claude")).toBe("Claude Code");
    expect(vendorName(agents, "codex")).toBe("Codex");
    expect(vendorName(agents, "gemini")).toBe("gemini");
    expect(vendorName(undefined, "codex")).toBe("codex");
  });

  it("本地零点可按整天偏移，跨月跨年由 Date 归一", () => {
    const now = new Date(2026, 11, 31, 23, 59);
    expect(startOfLocalDay(now).getTime()).toBe(new Date(2026, 11, 31).getTime());
    expect(startOfLocalDay(now, 1).getTime()).toBe(new Date(2027, 0, 1).getTime());
    expect(startOfLocalDay(now, -1).getTime()).toBe(new Date(2026, 11, 30).getTime());
  });
});

describe("Google AI Ultra 月度共享池与已用占比工具", () => {
  it("识别 usage-share 窗口并按已用占比降序排列", () => {
    const monthly = { ...quota("google-ai-ultra", "google-ai-ultra:monthly"), remainingPct: 0.7 };
    const hydrogen = {
      ...quota("google-ai-ultra", "google-ai-ultra:usage-share:gemini-4-hydrogen"),
      label: "gemini-4-hydrogen",
      modelFamily: "usage-share:gemini-4-hydrogen",
      remainingPct: 84.8,
    };
    const neon = {
      ...quota("google-ai-ultra", "google-ai-ultra:usage-share:gemini-4-neon"),
      label: "gemini-4-neon",
      modelFamily: "usage-share:gemini-4-neon",
      remainingPct: 15.2,
    };

    expect(isUsageShareWindow(monthly)).toBe(false);
    expect(isUsageShareWindow(hydrogen)).toBe(true);
    expect(isUsageShareWindow(neon)).toBe(true);
    expect(pctOneDecimal(0.7)).toBe(0.7);
    expect(formatPctOneDecimal(0.7)).toBe("0.7");
    expect(usageSharePercent(0.7)).toBe(99.3);
    expect(usageSharePercent(15.2)).toBe(84.8);
    expect(usageSharePercent(84.8)).toBe(15.2);
    expect(sortUsageShareWindows([hydrogen, neon]).map((w) => w.label)).toEqual([
      "gemini-4-neon",
      "gemini-4-hydrogen",
    ]);
    expect(GOOGLE_AI_ULTRA_POOL_NOTE).toContain("不影响 Antigravity / Gemini App");
  });

  it("resetDetailLabel 展示本地时间与倒计时", () => {
    const current = new Date("2026-12-16T06:00:00Z");
    expect(resetDetailLabel("2027-01-01T08:00:00Z", current, "Asia/Shanghai")).toBe(
      "2027年1月1日 16:00 重置（16 天后）",
    );
    expect(resetDetailLabel(null, current)).toBe("重置时间未知");
  });
});
