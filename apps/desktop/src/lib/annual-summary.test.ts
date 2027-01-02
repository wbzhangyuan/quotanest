import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import type { AnnualUsageSummary } from "$protocol/AnnualUsageSummary";
import Dashboard from "../Dashboard.svelte";
import { buildAnnualCardModel, formatModelDisplayName, tokensToZhWords } from "../../../../plugins/usage/ui/annual-summary";
import type { DesktopReport, DesktopStatus, UsageReport } from "../ipc";

import { sampleSummary } from "./annual-fixture";

describe("年度 Token 年鉴模型与卡片渲染", () => {
  it("正确生成百亿级年鉴模型、徽章、换算与巅峰日标记", () => {
    const model = buildAnnualCardModel(sampleSummary, "demo-user");
    expect(model.handle).toBe("DEMO-USER");
    expect(model.serialTag).toBe("DEMO-USER #20261230");
    expect(model.heroNumber).toBe("558");
    expect(model.heroUnit).toBe("亿 Token");
    expect(model.personaTitle).toBe("百亿 Token · 守夜人");
    expect(model.sealSubtitle).toBe("守夜造物");
    expect(model.badges).toHaveLength(5);
    expect(model.badges[0].text).toBe("50B+ 俱乐部");
    expect(model.badges[1].text).toBe("135 天长跑不断档");
    expect(model.badges[2].text).toBe("通宵硬仗 ×1 · 连熬 6 夜");
    expect(model.badges[4].text).toBe("12.09 巅峰日 11.4 亿");
    expect(model.funComparison).toContain("《三体》全三册");
    expect(model.funComparison).toContain("代码量级");
    expect(model.estimatedCostLabel).toMatch(/^\$[\d,]+/);
    expect(model.cacheSavedLabel).toMatch(/^≈ \$[\d,]+/);
    expect(model.longestFocusValue).toBe("21");
    expect(model.longestFocusUnit).toBe("小时");
    expect(model.heatmapWeeks).toBe(48);
    expect(model.heatmapCells.some(cell => cell.day === "2026-12-09" && cell.level === 5)).toBe(true);
    expect(model.modelShares).toHaveLength(2);
    expect(model.modelShares[0].name).toBe("GPT-5");
    expect(model.modelShares[0].sharePct).toBeCloseTo(81.0, 0);
    expect(model.monthlyEvolution).toHaveLength(12);
    expect(model.monthlyEvolution[0].active).toBe(false);
    expect(model.monthlyEvolution[1].topModel).toBe("GPT-5 Codex");
    expect(model.monthlyEvolution[1].topModelSharePct).toBe(100);
    expect(model.monthlyEvolution[11].topModel).toBe("GPT-5");
    expect(model.monthlyEvolution[11].topModelSharePct).toBe(70);
    expect(model.quoteLine1).toContain("五百五十八亿 Token");
    expect(model.quoteLine2).toContain("2027");
  });

  it("空年度数据优雅兜底且无 NaN", () => {
    const empty: AnnualUsageSummary = {
      ...sampleSummary,
      firstDay: null,
      lastDay: null,
      input: 0,
      output: 0,
      cacheRead: 0,
      cacheWrite: 0,
      totalTokens: 0,
      activeDays: 0,
      longestStreakDays: 0,
      sessionCount: 0,
      turnCount: 0,
      lateNightSharePct: 0,
      peakHour: null,
      hourlyTokens: new Array(24).fill(0),
      allNighterCount: 0,
      longestLateNightStreak: 0,
      longestFocusMinutes: 0,
      longestFocusStart: null,
      longestFocusEnd: null,
      peakDay: null,
      peakDayTokens: 0,
      vendors: [],
      models: [],
      daily: [],
      monthlyModels: [],
    };
    const model = buildAnnualCardModel(empty, "");
    expect(model.isEmpty).toBe(true);
    expect(model.heroNumber).toBe("0");
    expect(model.estimatedCostLabel).toBe("$0");
    expect(JSON.stringify(model)).not.toContain("NaN");
  });

  it("格式化中文大数与模型名称并合并思考档位后缀", () => {
    expect(tokensToZhWords(55_800_000_000)).toBe("五百五十八亿");
    expect(tokensToZhWords(10_500_000_000)).toBe("一百零五亿");
    expect(formatModelDisplayName("gpt-5")).toBe("GPT-5");
    expect(formatModelDisplayName("claude-sonnet-4-5-20250929")).toBe("Claude Sonnet 4 5");
    expect(formatModelDisplayName("gemini-2.5-pro-high")).toBe("Gemini 2.5 Pro");
    expect(formatModelDisplayName("gemini-2.5-flash-tiered-high")).toBe("Gemini 2.5 Flash");
    expect(formatModelDisplayName("claude-opus-4-6-medium")).toBe("Claude Opus 4 6");
  });

  it("主界面年度总结页完整渲染设计稿全部核心区域与刷新/下载按钮", () => {
    const now = new Date(2026, 11, 31, 18, 0);
    const report: UsageReport = {
      schemaVersion: 1,
      generatedAt: now.toISOString(),
      notices: {},
      accounts: [],
      sessions: [],
      turns: [],
      usage: [],
      quotas: [],
    };
    const desktopReport: DesktopReport = { report, currentQuotas: {}, menuBarQuotaOptions: {} };
    const status: DesktopStatus = {
      serverName: "demo-user",
      sources: [],
      runtime: { started: true, quotaThresholds: [20, 5], staleAfterSeconds: 900, agents: [] },
    };
    const html = render(Dashboard, {
      props: {
        initialReport: desktopReport,
        initialStatus: status,
        initialNow: now,
        initialTimeZone: "Asia/Taipei",
        initialPage: "annual",
        initialAnnualSummary: sampleSummary,
      },
    }).body;
    for (const expected of [
      "年度总结",
      "手动刷新",
      "下载高清图片",
      "ARCHIVED · LOCAL ONLY · QUOTANEST",
      "年度 Token 汇总",
      "年度总 Token 消耗",
      "并肩天数与连击",
      "对话与交锋",
      "夜战与作息峰值",
      "巅峰与最长专注",
      "年度搭档 · 最偏爱 Agent 与模型用量占比",
      "各模型年度 Token 用量占比环形图",
      "月度模型演进 · 各月主力模型占比",
      "全年 Token 点阵年历",
      "由 QuotaNest 本地隐私统计生成",
      "不含对话正文与项目路径",
    ]) {
      expect(html).toContain(expected);
    }
    expect(html).not.toContain("Asia/Taipei");
    expect(html).not.toContain("NaN");
  });
});

it("超过四个来源仍保留总量且百分比闭合", () => {
  const vendors = [55, 42, 21, 20, 19].map((totalTokens, index) => ({
    ...sampleSummary.vendors[0], vendor: String(index), totalTokens,
  }));
  const rows = buildAnnualCardModel({ ...sampleSummary, vendors }, "").vendors;
  expect(rows).toHaveLength(4);
  expect(rows[3]).toMatchObject({ name: "其他", totalTokens: 39 });
  expect(rows.reduce((sum, row) => sum + row.sharePct, 0)).toBe(100);
});
