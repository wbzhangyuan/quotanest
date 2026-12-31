// 接缝测试：黄金夹具 `protocol/fixtures/report-full.json` + 一份控制面状态
// 一路走到渲染出来的 HTML。单测证明每个纯函数对，这条证明它们被接在了正确的位置——
// 块的顺序、账号回退、动态行数、偏低着色、notices、今日 token 千分位。
//
// 用 Svelte 的服务端渲染跑组件：不需要浏览器，也不碰 tauri。`Popover.svelte` 里
// 订阅与量高度都在 `onMount` / `$effect`，SSR 不执行，所以这里渲染的是它的三个子组件。

import { describe, expect, it } from "vitest";
import { render } from "svelte/server";

import type { DesktopStatus } from "$protocol/DesktopStatus";
import type { UsageReport } from "$protocol/UsageReport";

import fixture from "../../../protocol/fixtures/report-full.json";
import Actions from "./Actions.svelte";
import AgentCard from "./AgentCard.svelte";
import Header from "./Header.svelte";
import { version as appVersion } from "../src-tauri/tauri.conf.json";
import { accountLabel, todayTokens } from "./lib/view";

const report = fixture as unknown as UsageReport;

const status: DesktopStatus = {
  serverName: "MacBook Pro",
  sources: [],
  runtime: {
    started: true,
    agents: [
      { vendor: "claude", displayName: "Claude Code", detected: true },
      { vendor: "codex", displayName: "Codex", detected: true },
      { vendor: "gemini", displayName: "Gemini CLI", detected: false },
    ],
    quotaThresholds: [20, 5],
    staleAfterSeconds: 900,
  },
};

/** 夹具的 generatedAt 是 2026-09-19T05:54:34Z；本地（UTC+8）13:54。 */
const now = new Date("2026-09-19T05:55:00Z");

function text(html: string): string {
  return html.replace(/<[^>]*>/g, " ").replace(/\s+/g, " ").trim();
}

/**
 * 某个元素上同时挂着这两个类没有。Svelte 会往 class 里插自己的作用域类
 * （`dot svelte-abc123 on`），所以不能拿 "dot on" 直接 `toContain`。
 */
function hasClasses(html: string, base: string, extra: string): boolean {
  const pattern = new RegExp(`class="[^"]*\\b${base}\\b[^"]*\\b${extra}\\b[^"]*"`);
  return pattern.test(html);
}

function card(vendor: string, displayName: string): string {
  // 夹具里的窗口都属于当前账号或不带账号，与 core 派生的 currentQuotas 一致。
  const quotas = report.quotas.filter((q) => q.vendor === vendor);
  return render(AgentCard, {
    props: {
      displayName,
      account: accountLabel(report.accounts, vendor),
      quotas,
      thresholds: status.runtime.quotaThresholds,
      tokens: todayTokens(report.usage, vendor, now),
      notice: report.notices[vendor] ?? null,
      now,
    },
  }).body;
}

describe("头部", () => {
  it("关闭今日 Token 只隐藏用量行，保留额度", () => {
    const props = { displayName: "Codex", account: null, quotas: report.quotas.filter(q => q.vendor === "codex"), thresholds: [20, 0], tokens: 12345, notice: null, now };
    const shown = text(render(AgentCard, { props }).body);
    const hidden = text(render(AgentCard, { props: { ...props, showTokens: false } }).body);
    expect(shown).toContain("今日 token");
    expect(shown).toContain("12,345");
    expect(hidden).not.toContain("今日 token");
    expect(hidden).not.toContain("12,345");
    expect(hidden).toContain("Codex");
    for (const quota of props.quotas) expect(hidden).toContain(quota.label);
  });
  it("顶部栏保留品牌、软件版本与账号入口，不显示日期时间", () => {
    const html = render(Header, {
      props: {},
    }).body;

    expect(text(html)).toContain("QuotaNest");
    expect(text(html)).not.toContain("采集中");
    expect(html).toContain('aria-label="账号登录"');
    expect(html.match(/aria-label="软件版本"[^>]*>([^<]*)<\/span>/)?.[1]).toBe(`v${appVersion}`);
    expect(text(html)).not.toContain("本机 ·");
    expect(text(html)).not.toContain("更新于");
    expect(html).not.toContain('class="updated"');
  });

});

describe("Agent 块", () => {
  it("claude：两行额度、email 账号、今日 token 千分位", () => {
    const html = card("claude", "Claude Code");
    const flat = text(html);

    expect(flat).toContain("Claude Code");
    expect(flat).toContain("alice@example.com");
    // 报告里两个窗口，顺序照旧；43% 是 42.5 取整。
    expect(flat).toContain("5h");
    expect(flat).toContain("剩余 43%");
    expect(flat).toContain("周窗口 · fable");
    expect(flat).toContain("剩余 100%");
    // 2026-09-19T08:00Z 距 05:55Z 约 2 小时；周窗口显示具体重置日期。
    expect(flat).toContain("2 小时后重置");
    expect(flat).toContain("9月24日重置");
    // 夹具里 claude 的桶在 05:45Z = 本地 13:45，算今日：12345+6789+2345678+98765。
    expect(flat).toContain("今日 token 2,463,577");
    // 都没到 20%，不该出现警示类名与前缀。
    expect(hasClasses(html, "fill", "low")).toBe(false);
    expect(flat).not.toContain("额度偏低");
  });

  it("codex：0% 走「已用尽」，没有 plan 时退到 email，notices 画在块底", () => {
    const html = card("codex", "Codex");
    const flat = text(html);

    expect(flat).toContain("bob@example.com");
    expect(flat).toContain("主窗口");
    expect(flat).toContain("剩余 0%");
    expect(flat).toContain("已用尽");
    expect(hasClasses(html, "fill", "empty")).toBe(true);
    // resetAt 为空时「重置时间未知」被「已用尽」顶掉，不该两句都出现。
    expect(flat).not.toContain("重置时间未知");
    expect(flat).toContain("额度读取失败（未登录）");
    // codex 的桶在 03:15Z，本地 11:15，也算今日：4321+8765。
    expect(flat).toContain("今日 token 13,086");
  });

  it("偏低档位加前缀并换警示色", () => {
    const low = render(AgentCard, {
      props: {
        displayName: "Codex",
        account: null,
        quotas: [{ ...report.quotas[0], id: "x", remainingPct: 18, resetAt: "2026-09-19T06:43:00Z" }],
        thresholds: [20, 5],
        tokens: 0,
        notice: null,
        now,
      },
    }).body;

    expect(text(low)).toContain("额度偏低 · 48 分钟后重置");
    expect(hasClasses(low, "fill", "low")).toBe(true);
    // 账号缺失时那一格根本不画。
    expect(text(low)).not.toContain("账号");
  });
});

describe("底部按钮", () => {
  it("设置就绪时可启用预警推送", () => {
    const html = render(Actions, {
      props: {
        pushEnabled: false,
        settingsReady: true,
        started: true,
        busy: false,
        onMain: () => {},
        onRefresh: () => {},
        onToggle: () => {},
        onQuit: () => {},
      },
    }).body;

    expect(text(html)).toContain("打开主界面");
    expect(text(html)).toContain("立即刷新");
    expect(text(html)).toContain("启用预警通知");
    expect(text(html)).not.toContain("暂停采集");
    expect(html).toContain('aria-label="退出 QuotaNest"');
    expect(html).not.toContain("disabled");
  });

  it("推送已启用时可暂停，采集未启动不影响偏好", () => {
    const html = render(Actions, {
      props: {
        pushEnabled: true,
        settingsReady: true,
        started: false,
        busy: false,
        onMain: () => {},
        onRefresh: () => {},
        onToggle: () => {},
        onQuit: () => {},
      },
    }).body;

    expect(text(html)).toContain("暂停预警通知");
    expect(html).toContain('aria-pressed="true"');
    expect(html.match(/disabled/g)?.length).toBe(1);
  });
});

// 额度种类由报告决定，套餐名称只负责账号展示，不用来补造或隐藏窗口。
describe("不同账号的实际额度窗口", () => {
  function renderQuotas(quotas: UsageReport["quotas"], displayName = "Codex", account = "pro") {
    return render(AgentCard, {
      props: { displayName, account, quotas, thresholds: [20, 5], tokens: 128640, notice: null, now },
    }).body;
  }
  const weekly = {
    ...report.quotas[0], vendor: "codex", id: "codex:weekly", label: "每周",
    windowDurationSeconds: 604800, modelFamily: null, remainingPct: 56,
  };
  const session = { ...weekly, id: "codex:session", label: "5 小时", windowDurationSeconds: 18000, remainingPct: 18 };

  it("Claude 的会话、周额度与 Fable5 独立额度各有自己的进度条", () => {
    const quotas = [
      { ...session, vendor: "claude", id: "claude:session" },
      { ...weekly, vendor: "claude", id: "claude:weekly" },
      { ...weekly, vendor: "claude", id: "claude:fable5", label: "每周 · Fable5", modelFamily: "fable5", remainingPct: 72 },
    ];
    const html = renderQuotas(quotas, "Claude Code", "max");
    expect(html.match(/role="progressbar"/g)).toHaveLength(3);
    expect(html).toContain('aria-label="每周 · Fable5" aria-valuenow="72"');
    expect(text(html).indexOf("5 小时")).toBeLessThan(text(html).indexOf("每周"));
    expect(text(html).indexOf("每周")).toBeLessThan(text(html).indexOf("Fable5"));
  });

  it("只有周额度的 Pro 不补造 5 小时额度", () => {
    const html = renderQuotas([weekly]);
    expect(html.match(/role="progressbar"/g)).toHaveLength(1);
    expect(text(html)).toContain("每周");
    expect(text(html)).not.toContain("5 小时");
  });

  it("同时返回两种额度的 Pro 两条都显示，包括已用尽的窗口", () => {
    const html = renderQuotas([{ ...session, remainingPct: 0 }, weekly]);
    expect(html.match(/role="progressbar"/g)).toHaveLength(2);
    expect(text(html)).toContain("5 小时");
    expect(text(html)).toContain("已用尽");
    expect(text(html)).toContain("每周");
  });

  it("缺少额度时显示无读数，不用 0% 或 100% 冒充额度", () => {
    const html = renderQuotas([]);
    expect(html).not.toContain('role="progressbar"');
    expect(text(html)).toContain("暂无额度读数");
  });

  it("Antigravity 双主窗口与三项模型分组自动分层渲染", () => {
    const quotas = [
      { ...session, vendor: "antigravity", id: "ag:5h", label: "5 小时", remainingPct: 63 },
      { ...weekly, vendor: "antigravity", id: "ag:weekly", label: "每周", remainingPct: 76 },
      { ...session, vendor: "antigravity", id: "ag:cg5", label: "5 小时 · Claude / GPT", modelFamily: "claude_gpt", remainingPct: 100 },
      { ...weekly, vendor: "antigravity", id: "ag:cgw", label: "每周 · Claude / GPT", modelFamily: "claude_gpt", remainingPct: 100 },
      { ...weekly, vendor: "antigravity", id: "ag:arg", label: "每周 · Gemini 4 Argon", modelFamily: "gemini4_argon", remainingPct: 100 },
    ];
    const html = render(AgentCard, {
      props: { vendor: "antigravity", displayName: "Antigravity", account: "user@example.com", quotas, thresholds: [20, 0], tokens: 31920025, notice: null, now },
    }).body;
    const flat = text(html);
    expect(html.match(/role="progressbar"/g)).toHaveLength(5);
    expect(flat).toContain("专项模型额度（3）");
    expect(flat).toContain("3 项 100%");
    expect(html).toContain('aria-expanded="false"');
    expect(flat).toContain("今日 token 31,920,025");
    expect(flat).toContain("剩余 63%");
    expect(flat).toContain("剩余 76%");
    expect(flat).toContain("每周 · Gemini 4 Argon");
  });

  it("专项模型额度含已用尽项时折叠行直接标红提示", () => {
    const quotas = [
      { ...session, vendor: "antigravity", id: "ag:5h", label: "5 小时", remainingPct: 72 },
      { ...weekly, vendor: "antigravity", id: "ag:weekly", label: "每周", remainingPct: 85 },
      { ...session, vendor: "antigravity", id: "ag:cg5", label: "5 小时 · Claude / GPT", modelFamily: "claude_gpt", remainingPct: 100 },
      { ...weekly, vendor: "antigravity", id: "ag:cgw", label: "每周 · Claude / GPT", modelFamily: "claude_gpt", remainingPct: 0, resetAt: null },
    ];
    const html = render(AgentCard, {
      props: { vendor: "antigravity", displayName: "Antigravity", account: "user@example.com", quotas, thresholds: [20, 0], tokens: 125883902, notice: null, now },
    }).body;
    const flat = text(html);
    expect(flat).toContain("专项模型额度（2）");
    expect(flat).toContain("1 项已用尽");
    expect(hasClasses(html, "sub-summary", "empty")).toBe(true);
    expect(html).toContain('id="sub-pools-antigravity"');
  });

  it("Google AI Ultra 第三方月度额度按 1 位小数与降序已用构成渲染并展示隔离说明", () => {
    const ultraNow = new Date("2026-12-16T06:00:00Z");
    const quotas = [
      {
        ...weekly,
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:monthly",
        label: "30 天",
        remainingPct: 0.7,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: 2_592_000,
        modelFamily: null,
      },
      {
        ...weekly,
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:usage-share:gemini-4-hydrogen",
        label: "gemini-4-hydrogen",
        remainingPct: 84.8,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: null,
        modelFamily: "usage-share:gemini-4-hydrogen",
      },
      {
        ...weekly,
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:usage-share:gemini-4-neon",
        label: "gemini-4-neon",
        remainingPct: 15.2,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: null,
        modelFamily: "usage-share:gemini-4-neon",
      },
    ];
    const html = render(AgentCard, {
      props: {
        vendor: "google-ai-ultra",
        displayName: "Google AI Ultra (第三方)",
        account: null,
        quotas,
        thresholds: [20, 0],
        tokens: null,
        showTokens: false,
        notice: null,
        now: ultraNow,
        timeZone: "Asia/Shanghai",
      },
    }).body;
    const flat = text(html);
    expect(flat).toContain("Google AI Ultra (第三方)");
    expect(flat).toContain("月度额度");
    expect(flat).toContain("剩余 0.7%");
    expect(flat).toContain("2027年1月1日重置");
    expect(flat).toContain("已用构成（降序占比）");
    expect(flat).toContain("已用占比 84.8%");
    expect(flat).toContain("已用占比 15.2%");
    expect(flat.indexOf("gemini-4-neon")).toBeLessThan(flat.indexOf("gemini-4-hydrogen"));
    expect(flat).toContain("第三方应用（Pi 等）独立月度共享池，不影响 Antigravity / Gemini App");
    // 只有主月度额度作为 progressbar，usage-share 不参与专项额度折叠区
    expect(html.match(/role="progressbar"/g)).toHaveLength(1);
    expect(flat).not.toContain("专项模型额度");
  });
});
