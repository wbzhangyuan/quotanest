import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import Dashboard from "./Dashboard.svelte";
import { version as appVersion } from "../src-tauri/tauri.conf.json";
import type { DesktopReport, DesktopStatus, UsageReport } from "./ipc";

const now = new Date(2026, 8, 21, 14, 30);
const at = now.toISOString();
const status: DesktopStatus = { serverName: "MacBook Pro", sources: [], runtime: { started: true, quotaThresholds: [20, 5], staleAfterSeconds: 900, agents: [
  { vendor: "claude", displayName: "Claude Code", detected: true }, { vendor: "codex", displayName: "Codex", detected: true },
] } };
function report(): UsageReport {
  return { schemaVersion: 1, generatedAt: at, notices: {}, accounts: [], sessions: [], turns: [],
    usage: [{ vendor: "codex", start: at, model: "gpt-model", input: 10, output: 20, cacheRead: 70, cacheWrite: 0 }],
    quotas: [
      { vendor: "claude", id: "5h", label: "5 小时", remainingPct: 68 },
      { vendor: "claude", id: "weekly", label: "每周", remainingPct: 42 },
      { vendor: "claude", id: "fable", label: "每周 · Fable5", remainingPct: 83 },
      { vendor: "codex", id: "weekly", label: "每周", remainingPct: 0 },
    ].map(q => ({ ...q, observedAt: at, resetAt: null, windowDurationSeconds: null, accountKey: null, modelFamily: null })),
  };
}
/**
 * `currentQuotas` 在真实路径由 core 的 current_account_quotas 派生；这里按同一规则手写夹具：
 * 当前账号的窗口加不带账号的窗口。判定本身的用例在 core 的 tests/compact_summary.rs。
 */
function desktop(data: UsageReport): DesktopReport {
  const currentQuotas: Record<string, typeof data.quotas> = {};
  for (const vendor of new Set([...data.accounts.map(a => a.vendor), ...data.quotas.map(q => q.vendor)])) {
    const current = data.accounts.find(a => a.vendor === vendor && a.isCurrent)?.key ?? null;
    currentQuotas[vendor] = data.quotas.filter(q => q.vendor === vendor && (q.accountKey === null || q.accountKey === current));
  }
  return { report: data, currentQuotas, menuBarQuotaOptions: {} };
}
describe("主界面设计图契约", () => {
  it("完整保留设计图中的筛选、统计、图表与两列排行，总览不含明细", () => {
    const data = report();
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: data.usage } }).body;
    for (const label of ["使用分析", "设备管理", "所有设备", "7 天", "30 天", "自定义", "总 Token", "输入 Token", "输出 Token", "缓存命中", "用量趋势", "模型用量分布", "按模型查看", "按设备查看"]) expect(html).toContain(label);
    expect(html).not.toContain("详细用量明细");
    expect(html).toMatch(/缓存写入<\/span><strong[^>]*>0<\/strong>/);
    expect(html).toContain("暂无对比");
    expect(html).not.toContain("NaN");
    expect(html).toMatch(/id="quota-heading"[^>]*>当前额度/);
    expect(html.match(/role="progressbar"/g)).toHaveLength(4);
  });
  it("使用分析和设备页共用交互明细，总览不显示明细", () => {
    const data = report();
    const initialHistory = data.usage;
    for (const initialPage of ["overview", "usage", "devices"]) {
      const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory, initialPage } }).body;
      expect(html.includes("详细用量明细")).toBe(["usage", "devices"].includes(initialPage));
      expect(html.includes('aria-label="设置明细列"')).toBe(["usage", "devices"].includes(initialPage));
      expect(html).not.toContain("账号管理");
      expect(html).not.toContain("额度详情");
      expect(html).not.toContain("数据导出");
      expect(html).not.toContain("已发现账号");
      expect(/class="header-meta/.test(html)).toBe(initialPage !== "devices");
      expect(html.match(/class="comparison\b/g) ?? []).toHaveLength(initialPage === "devices" ? 0 : 5);
      expect(html).not.toContain('aria-label="统计日期"');
      expect(html).not.toContain('aria-label="选择统计时间范围"');
      expect(html).not.toContain('class="page-footer');
      expect(html).not.toContain("仅统计已入账用量");
      expect(html).not.toContain('class="notification');
    }
  });
  it("侧栏底部设置卡片下方显示软件版本", () => {
    const html = render(Dashboard, { props: { initialReport: desktop(report()), initialStatus: status, initialNow: now } }).body;
    expect(html).toMatch(/class="settings-card\s/);
    expect(html).not.toMatch(/class="device(?:\s|")/);
    expect(html).toContain('aria-label="设置"');
    expect(html.match(/class="settings-card[\s\S]*?<\/button><p class="app-version[^>]*aria-label="软件版本"[^>]*>([^<]*)<\/p>/)?.[1]).toBe(`v${appVersion}`);
  });
  it.each([[0, "0"], [50, "0.1K"]])("缓存写入总量为 %i 时始终显示卡片和格式化数值", (cacheWrite, label) => {
    const data = report();
    const bucket = { ...data.usage[0], vendor: "claude", cacheWrite };
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: [bucket] } }).body;
    expect(html).toMatch(/class="metric metric-cacheWrite/);
    expect(html).toMatch(new RegExp(`缓存写入</span><strong[^>]*>${label}</strong>`));
    expect(html).toContain("缓存命中");
  });
  it("总览的汇总、纵轴、圆环和排行使用统一缩写，其他页面保留完整数值", () => {
    const data = report();
    const initialHistory = [{ ...data.usage[0], input: 9_990_225, output: 982_449, cacheRead: 249_801_305 }];
    const props = { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory };
    const html = render(Dashboard, { props }).body;
    for (const [label, formatted] of [["总 Token", "260.8M"], ["输入 Token", "10.0M"], ["输出 Token", "982.4K"], ["缓存命中", "249.8M"]]) {
      expect(html.match(new RegExp(`${label}</span><strong[^>]*title="([^"]+)"[^>]*>([^<]+)</strong>`))?.slice(1)).toEqual([formatted, formatted]);
    }
    expect([...html.matchAll(/text-anchor="end"[^>]*>([^<]+)<\/text>/g)].map(match => match[1])).toContain("300.0M");
    expect(html.match(/class="donut-label[^"]*"><strong[^>]*>([^<]+)/)?.[1]).toBe("260.8M");
    expect(html.match(/class="numeric[^"]*">260\.8M<\/td>/g)).toHaveLength(2);
    expect(html).not.toContain("260,773,979");
    for (const initialPage of ["usage", "devices"] as const) {
      expect(render(Dashboard, { props: { ...props, initialPage } }).body).toContain("260,773,979");
    }
  });
  it("模型表只列出账本中的真实模型，并使用来源官方图标", () => {
    const data = report();
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now,
      initialHistory: data.usage } }).body;
    expect(html).toContain('aria-label="查看 gpt-model 用量"');
    expect(html).not.toContain('aria-label="查看 Claude 用量"');
    expect(html).not.toContain('aria-label="查看 Codex 用量"');
    expect(html).not.toContain('aria-label="查看 GPT 用量"');
    expect(html).not.toContain('aria-label="查看 DeepSeek 用量"');
    expect(html).toContain("claude.png");
    expect(html).toContain("data:image/svg+xml");
    expect(html).toContain('media="(prefers-color-scheme: dark)"');
  });
  it("单一模型占满圆环，多个模型才显示分隔缝", () => {
    const data = report();
    const codex = data.usage[0];
    const claude = { ...codex, vendor: "claude", input: 0, output: 0, cacheRead: 0, cacheWrite: 0 };
    const renderRing = (buckets: typeof codex[]) => render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: buckets } }).body;
    const circle = (html: string) => html.match(/<circle[^>]*stroke="var\(--dash-blue\)"[^>]*>/)?.[0];
    expect(circle(renderRing([codex, claude]))).not.toContain("stroke-dasharray");
    expect(circle(renderRing([codex, { ...claude, input: 10 }]))).toContain("stroke-dasharray");
  });
  it("本机没有已使用来源时展示空状态", () => {
    const data = report(); data.usage = []; data.quotas = [];
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: { ...status, runtime: { ...status.runtime, agents: [] } }, initialNow: now,
      initialHistory: [] } }).body;
    expect(html).toContain("该时间范围暂无模型用量");
    expect(html).toMatch(/缓存写入<\/span><strong[^>]*>0<\/strong>/);
    expect(html).not.toContain('aria-label="查看 Claude 用量"');
  });
  it("环图合并同一来源为 Claude 与 GPT，明细表仍区分具体模型", () => {
    const data = report();
    const history = [data.usage[0], { ...data.usage[0], model: "second-model", input: 110 }, { ...data.usage[0], vendor: "claude" }];
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: history } }).body;
    const legend = html.match(/class="composition-legend[\s\S]*?<\/section>/)?.[0] ?? "";
    expect(html.match(/class="composition-row/g)).toHaveLength(2);
    expect(legend).toContain("Claude");
    expect(legend).toContain("GPT");
    expect(legend).not.toContain("gpt-model");
    expect(legend).not.toContain("second-model");
    expect(legend).toContain("75.0%");
    expect(legend).toContain("25.0%");
    expect(html.match(/aria-label="查看 gpt-model 用量"/g)).toHaveLength(2);
    expect(html).toContain('aria-label="查看 second-model 用量"');
    expect(html).toContain("50.0%");
    expect(html).toContain("25.0%");
  });
  it("前期有记录时展示涨跌与比较期间，无限增长不伪造百分比", () => {
    const data = report();
    const old = { ...data.usage[0], start: new Date(+now - 86400000).toISOString(), input: 0, output: 40, cacheRead: 140 };
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: [...data.usage, old] } }).body;
    expect(html).toContain("较昨日"); expect(html).toContain("新增"); expect(html).toContain("50%");
    expect(html).toContain("↓"); expect(html).toContain("↑"); expect(html).not.toContain("Infinity");
  });
  it("总览仍展示 Claude 三额度、Codex 仅周额度且零值不消失", () => {
    const html = render(Dashboard, { props: { initialReport: desktop(report()), initialStatus: status, initialNow: now, initialPage: "overview" } }).body;
    expect(html.match(/role="progressbar"/g)).toHaveLength(4);
    expect(html).toContain("Fable5"); expect(html).toContain('aria-valuenow="0"');
    expect(html).not.toContain('aria-label="Codex 5 小时"');
  });
  it("移除独立详情页后，总览仍只展示当前账号窗口", () => {
    const data = report();
    data.accounts = ["a", "b"].map(key => ({ key, vendor: "codex", email: `${key}@example.com`, plan: "pro", observedAt: at, isCurrent: key === "a" }));
    data.quotas = data.quotas.filter(q => q.vendor === "codex").flatMap(q => ["a", "b"].map(key => ({ ...q, id: `weekly-${key}`, accountKey: key })));
    const overviewHtml = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: data.usage } }).body;
    expect(overviewHtml.match(/role="progressbar"/g)).toHaveLength(1);
    expect(overviewHtml).not.toContain("b@example.com");
  });
  it("未读到账本时所有指标显示占位，不能误报零用量", () => {
    const html = render(Dashboard, { props: { initialReport: null, initialStatus: status, initialNow: now } }).body;
    expect(html).toMatch(/总 Token<\/span><strong[^>]*>—<\/strong>/);
    expect(html).toMatch(/缓存写入<\/span><strong[^>]*>—<\/strong>/);
    expect(html).not.toMatch(/总 Token<\/span><strong[^>]*>0<\/strong>/);
  });
  it("历史查询失败时展示错误与重试入口，五个统计卡片显示占位", () => {
    const message = "历史用量读取失败：模拟失败";
    const html = render(Dashboard, {
      props: { initialReport: desktop(report()), initialStatus: status, initialNow: now, initialHistory: null, initialHistoryError: message },
    }).body;
    expect(html).toContain(message);
    expect(html).toContain("重试历史查询");
    for (const label of ["总 Token", "输入 Token", "输出 Token", "缓存命中", "缓存写入"]) {
      expect(html).toMatch(new RegExp(`${label}</span><strong[^>]*>—</strong>`));
    }
  });
  it("用量分析查询失败后隐藏缓存的环图与图例", () => {
    const data = report();
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status,
      initialNow: now, initialHistory: data.usage, initialHistoryError: "查询失败", initialPage: "usage" } }).body;
    expect(html).toContain("查询失败");
    expect(html).not.toContain('pathLength="100"');
    expect(html).not.toContain('class="composition-row');
  });
  it("设备页只显示真实本机及今日模型明细，来源汇总与七项指标一致", () => {
    const data = report();
    const history = [...data.usage, { ...data.usage[0], vendor: "claude", cacheWrite: 100 },
      { ...data.usage[0], start: new Date(+now - 86400000).toISOString(), model: "yesterday-only", input: 1000 }];
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: status, initialNow: now, initialHistory: history, initialPage: "devices" } }).body;
    expect(html).toMatch(/<h2[^>]*id="device-overview-heading"[^>]*>数据总览<\/h2>/);
    expect(html).toContain("来源用量分布");
    expect(html.match(/class="device-card /g)).toHaveLength(1);
    expect(html.match(/class="metric metric-/g)).toHaveLength(7);
    expect(html.match(/class="composition-row/g)).toHaveLength(2);
    expect(html).toMatch(/总 Token<\/span><strong[^>]*>300<\/strong>/);
    expect(html).toMatch(/缓存写入<\/span><strong[^>]*>100<\/strong>/);
    expect(html).toContain("66.7%"); expect(html).toContain("33.3%");
    expect(html).not.toContain("yesterday-only");
    expect(html).not.toContain(">操作</th>");
    expect(html).not.toContain("row-title");
    expect(html).not.toContain("较昨日");
    for (const label of ["明细分组", "按设备", "按模型", "搜索用量明细", "筛选用量明细", "设置明细列", "选择全部明细", "导出", "成本", "速度", "今日"]) expect(html).toContain(label);
    for (const removed of ["筛选设备", "统计时间范围", "查看设备用量", "其他设备尚未接入", "多设备 · 一站式"]) expect(html).not.toContain(removed);
  });
  it.each(["empty", "loading", "error"])("设备页区分 %s 状态，不把失败或未读取当成零", (state) => {
    const data = report();
    const html = render(Dashboard, { props: { initialReport: desktop(data), initialStatus: null, initialNow: now,
      initialHistory: state === "loading" ? null : state === "empty" ? [] : data.usage,
      initialHistoryError: state === "error" ? "历史查询失败" : null, initialPage: "devices" } }).body;
    expect(html).toContain("状态未知");
    expect(html).toMatch(new RegExp(`总 Token</span><strong[^>]*>${state === "empty" ? "0" : "—"}</strong>`));
    expect(html).toContain(state === "empty" ? "该时间范围暂无已入账用量" : state === "loading" ? "正在读取历史用量" : "重试历史查询");
    expect(html).not.toContain('class="composition-row');
  });
  it("Antigravity 独立出现在来源筛选、按模型查看与当前额度，且受主界面显示开关控制", () => {
    const data = report();
    const agyBucket = { start: data.usage[0].start, vendor: "antigravity", model: "gemini-4-neon-high", input: 500, output: 100, cacheRead: 1400, cacheWrite: 0 };
    const agyQuotas = [
      { vendor: "antigravity", id: "antigravity:gemini-5h", label: "5 小时", remainingPct: 53.3, observedAt: at, resetAt: null, windowDurationSeconds: 18000, accountKey: null, modelFamily: null },
      { vendor: "antigravity", id: "antigravity:gemini-weekly", label: "每周", remainingPct: 86.8, observedAt: at, resetAt: null, windowDurationSeconds: 604800, accountKey: null, modelFamily: null },
    ];
    const statusWithAgy = { ...status, runtime: { ...status.runtime, agents: [...status.runtime.agents, { vendor: "antigravity", displayName: "Antigravity", detected: true }] } };
    const reportWithAgy = desktop({ ...data, usage: [...data.usage, agyBucket], quotas: [...data.quotas, ...agyQuotas] });
    const html = render(Dashboard, { props: { initialReport: reportWithAgy, initialStatus: statusWithAgy, initialNow: now, initialHistory: [...data.usage, agyBucket] } }).body;
    const filterBar = html.match(/aria-label="筛选模型来源"[\s\S]*?<\/div>/)?.[0] ?? "";
    expect(filterBar).toContain("Antigravity");
    expect(filterBar).not.toContain("其他");
    const ranking = html.match(/aria-label="按模型查看用量"[\s\S]*?<\/table>/)?.[0] ?? "";
    expect(ranking).toContain("gemini-4-neon-high");
    expect(ranking).toMatch(/class="[^"]*\bvendor-logo\b[^"]*\bantigravity\b[^"]*"[^>]*>(?:<!--.*?-->)*<img\b/);
    const quotaSection = html.match(/aria-labelledby="quota-heading"[\s\S]*?<\/section>/)?.[0] ?? "";
    expect(quotaSection).toContain("Antigravity");
    expect(quotaSection).toContain("5 小时");
    expect(quotaSection).toContain("剩余 53%");
    expect(quotaSection).toContain("剩余 87%");

    // 在「主界面显示」关闭 Antigravity 后，筛选条、模型排行、汇总指标与当前额度全部隐藏该来源。
    const hiddenHtml = render(Dashboard, {
      props: {
        initialReport: reportWithAgy,
        initialStatus: statusWithAgy,
        initialSettings: { preferences: { displayRules: [], dashboardItems: { codex: true, claude: true, antigravity: false } } } as never,
        initialNow: now,
        initialHistory: [...data.usage, agyBucket],
      },
    }).body;
    expect(hiddenHtml.match(/aria-label="筛选模型来源"[\s\S]*?<\/div>/)?.[0] ?? "").not.toContain("Antigravity");
    expect(hiddenHtml.match(/aria-label="按模型查看用量"[\s\S]*?<\/table>/)?.[0] ?? "").not.toContain("gemini-4-neon-high");
    expect(hiddenHtml.match(/aria-labelledby="quota-heading"[\s\S]*?<\/section>/)?.[0] ?? "").not.toContain("Antigravity");
    expect(hiddenHtml).toMatch(/总 Token<\/span><strong[^>]*>0\.1K<\/strong>/);
  });

  it("Google AI Ultra 第三方月度额度在总览当前额度区展示剩余与已用、本地重置时间、降序已用构成与隔离说明", () => {
    const data = report();
    const ultraNow = new Date("2026-12-16T06:00:00Z");
    const ultraAt = ultraNow.toISOString();
    const ultraQuotas = [
      {
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:monthly",
        label: "30 天",
        remainingPct: 0.7,
        observedAt: ultraAt,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: 2_592_000,
        accountKey: null,
        modelFamily: null,
      },
      {
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:usage-share:gemini-4-hydrogen",
        label: "gemini-4-hydrogen",
        remainingPct: 84.8,
        observedAt: ultraAt,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: null,
        accountKey: null,
        modelFamily: "usage-share:gemini-4-hydrogen",
      },
      {
        vendor: "google-ai-ultra",
        id: "google-ai-ultra:usage-share:gemini-4-neon",
        label: "gemini-4-neon",
        remainingPct: 15.2,
        observedAt: ultraAt,
        resetAt: "2027-01-01T08:00:00.000000Z",
        windowDurationSeconds: null,
        accountKey: null,
        modelFamily: "usage-share:gemini-4-neon",
      },
    ];
    const statusWithUltra = {
      ...status,
      runtime: {
        ...status.runtime,
        agents: [
          ...status.runtime.agents,
          { vendor: "google-ai-ultra", displayName: "Google AI Ultra (第三方)", detected: true },
        ],
      },
    };
    const reportWithUltra = desktop({ ...data, quotas: [...data.quotas, ...ultraQuotas] });
    const html = render(Dashboard, {
      props: {
        initialReport: reportWithUltra,
        initialStatus: statusWithUltra,
        initialNow: ultraNow,
        initialHistory: data.usage,
      },
    }).body;
    const quotaSection = html.match(/aria-labelledby="quota-heading"[\s\S]*?<\/section>/)?.[0] ?? "";
    expect(quotaSection).toContain("Google AI Ultra (第三方)");
    expect(quotaSection).toContain("月度额度");
    expect(quotaSection).toContain("剩余 0.7% · 已用 99.3%");
    expect(quotaSection).toContain("2027年1月1日 16:00 重置（16 天后）");
    expect(quotaSection).toContain("已用构成（降序占比）");
    expect(quotaSection).toContain("已用占比 84.8%");
    expect(quotaSection).toContain("已用占比 15.2%");
    expect(quotaSection.indexOf("gemini-4-neon")).toBeLessThan(quotaSection.indexOf("gemini-4-hydrogen"));
    expect(quotaSection).toContain("第三方应用（Pi 等）独立月度共享池，不影响 Antigravity / Gemini App");
  });

  it("动态插件页签按贡献点追加到导航，支持多插件独立页签与无图标回退", () => {
    const data = report();
    const initialDashboardSlots = [
      { pluginId: "pomodoro", pluginName: "番茄钟", contribution: { id: "report", slot: "dashboard" as const, title: "番茄钟用时", icon: "clock", order: 50, visibility: "pomodoro" } },
      { pluginId: "skill-usage", pluginName: "Skill 使用率", contribution: { id: "dashboard", slot: "dashboard" as const, title: "Skill 使用率", icon: "layers", order: 60 } },
      { pluginId: "custom-board", pluginName: "自定义看板", contribution: { id: "main", slot: "dashboard" as const, title: "自定义看板", order: 70 } },
    ];
    const html = render(Dashboard, {
      props: {
        initialReport: desktop(data),
        initialStatus: status,
        initialNow: now,
        initialHistory: data.usage,
        initialDashboardSlots,
      },
    }).body;
    const nav = html.match(/<nav aria-label="主导航"[\s\S]*?<\/nav>/)?.[0] ?? "";
    expect(nav).toContain("番茄钟用时");
    expect(nav).toContain("Skill 使用率");
    expect(nav).toContain("自定义看板");
    expect(nav.indexOf("设备管理")).toBeLessThan(nav.indexOf("番茄钟用时"));
    expect(nav.indexOf("番茄钟用时")).toBeLessThan(nav.indexOf("Skill 使用率"));
    expect(nav.indexOf("Skill 使用率")).toBeLessThan(nav.indexOf("自定义看板"));

    // 激活独立插件页签时，标题切换为该贡献点标题，且不渲染总览明细/图表。
    const activeHtml = render(Dashboard, {
      props: {
        initialReport: desktop(data),
        initialStatus: status,
        initialNow: now,
        initialHistory: data.usage,
        initialDashboardSlots,
        initialPage: "plugin:skill-usage:dashboard",
      },
    }).body;
    expect(activeHtml).toMatch(/<h1[^>]*>Skill 使用率<\/h1>/);
    expect(activeHtml).not.toContain("用量趋势");

    // 激活的插件页签被移除或隐藏时，自动回退到总览。
    const fallbackHtml = render(Dashboard, {
      props: {
        initialReport: desktop(data),
        initialStatus: status,
        initialNow: now,
        initialHistory: data.usage,
        initialDashboardSlots: [initialDashboardSlots[1]],
        initialPage: "plugin:pomodoro:report",
      },
    }).body;
    expect(fallbackHtml).toMatch(/<h1[^>]*>额度与用量<\/h1>/);
  });

});
