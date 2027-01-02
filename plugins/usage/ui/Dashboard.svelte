<script lang="ts">
  import type { PluginContext, SlotEntry } from "../../../packages/plugin-sdk/src";
  import type { DesktopReport, DesktopStatus } from "../../../packages/plugin-sdk/src/host";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { onMount, tick, untrack } from "svelte";

  type UnlistenFn = () => void;
  import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
  import { cacheHitRate, costSummary, costLabel, costDescription } from "../../../packages/plugin-ui/src/lib/usage-metrics";
  import type { TokenBucket } from "$protocol/TokenBucket";

  import { timeZoneLabel, effectiveTimeZone } from "../../../packages/plugin-ui/src/lib/time-zone";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import DashboardQuota from "../../../packages/plugin-ui/src/DashboardQuota.svelte";
  import DashboardDetails from "./DashboardDetails.svelte";
  import { formatOverviewTokens } from "../../../packages/plugin-ui/src/lib/usage-history";
  import UsageTrend from "../../../packages/plugin-ui/src/UsageTrend.svelte";
  import TokenActivity from "./TokenActivity.svelte";
  import AnnualSummary from "./AnnualSummary.svelte";
  import PluginSlots from "./RenderSlots.svelte";
  import type { AnnualUsageSummary } from "$protocol/AnnualUsageSummary";
  import { dashboardItems, isDashboardVendorVisible } from "../../../packages/plugin-ui/src/lib/popover-display";
  import ChoicePicker from "../../../packages/plugin-ui/src/ChoicePicker.svelte";
  import DatePicker from "../../../packages/plugin-ui/src/DatePicker.svelte";
  import SourceLogo from "../../../packages/plugin-ui/src/SourceLogo.svelte";
  import logo from "../../../packages/plugin-ui/src/assets/logo.png";
  import { accountLabel, clockLabel, formatThousands, todayTokens, updatedLabel, vendorName } from "../../../packages/plugin-ui/src/lib/view";
  import { ruleThresholds } from "../../../packages/plugin-ui/src/lib/display-rules";
  import { dateKey, modelRows, sourceRows, sourceName, sourceId, sources, periodBounds, changeRate, type DashboardRange, type UsageMetric, type DetailGroup } from "../../../packages/plugin-ui/src/lib/dashboard";
  import { filterUsage, sumTokens, tokenFields, tokenLabels } from "../../../packages/plugin-ui/src/lib/tokens";
  import { quotaFetchDisabledMessage } from "../../../packages/plugin-ui/src/lib/settings-catalog";
  import { createHistoryLoader } from "../../../packages/plugin-ui/src/lib/history-loader";

  let { context, initialReport = null, initialStatus = null, initialSettings = null, initialNow = new Date(), initialTimeZone = null, initialHistory = null, initialHistoryError = null, initialPage = "overview", initialDashboardSlots = [], initialAnnualSummary = null }: { context: PluginContext;
    initialReport?: DesktopReport | null; initialStatus?: DesktopStatus | null; initialSettings?: Awaited<ReturnType<typeof ipc.desktopSettings>> | null; initialNow?: Date; initialTimeZone?: string | null; initialHistory?: TokenBucket[] | null; initialHistoryError?: string | null; initialPage?: string; initialDashboardSlots?: SlotEntry[]; initialAnnualSummary?: AnnualUsageSummary | null;
  } = $props();
  const ipc = createHostClient(untrack(() => context));
  const appVersion = untrack(() => context.appVersion ?? "0.1.0");
  let desktopReport = $state(untrack(() => initialReport));
  const report = $derived(desktopReport?.report ?? null);
  const currentQuotas = $derived(desktopReport?.currentQuotas ?? {});
  let status = $state(untrack(() => initialStatus));
  let now = $state(untrack(() => initialNow));
  let timeZone = $state<string | null>(untrack(() => initialTimeZone));
  let settings = $state<Awaited<ReturnType<typeof ipc.desktopSettings>> | null>(untrack(() => initialSettings));
  let settingsError = $state("");
  let page = $state(untrack(() => initialPage));
  let vendor = $state("all");
  let device = $state("all");
  let range = $state<DashboardRange>("day");
  let customStart = $state(untrack(() => dateKey(initialNow, initialTimeZone)));
  let customEnd = $state(untrack(() => customStart));
  let draftStart = $state(untrack(() => customStart));
  let draftEnd = $state(untrack(() => customEnd));
  let dateError = $state("");
  let customDialog: HTMLDialogElement;
  let metric = $state<UsageMetric>("total");
  let detailGroup = $state<DetailGroup>("model");
  let deviceDetailGroup = $state<DetailGroup>("model");
  let pending = $state<string | null>(null);
  let error = $state<string | null>(null);
  const connectionError = "无法连接本机采集服务，请确认 QuotaNest 已启动后重试。";
  let loading = $state(untrack(() => initialReport === null));
  let mounted = $state(false);
  // `$state.raw`：这份数组只整体替换、不就地修改（见下面的 `syncHistory`），
  // 按引用比较即可；不用深响应代理，未变化时也就不会白白让依赖它的 `$derived` 重算。
  let history = $state.raw<TokenBucket[] | null>(untrack(() => initialHistory));
  let historyError = $state(untrack(() => initialHistoryError ?? ""));
  let retry = $state(0);
  // 与界面无关的历史查询状态机（docs/18「历史查询的刷新规则」）：按查询键发请求、
  // 丢弃过期响应、按存档修订号跳过不必要的数据替换。它自己的状态与上面这几个
  // `$state` 变量是分开的两份——组件每次 `load()` 落定后把它同步过来，
  // 这样界面代码不用关心加载器内部怎么判断「要不要真的取数」。
  const historyLoader = createHistoryLoader(ipc.usageHistory);
  let lastHistoryRetry = 0;
  function syncHistory() {
    // 只有引用真的变了才赋值：加载器在「未变化」时保留原数组引用（见
    // history-loader.ts），这里再挡一层，避免组件这侧不小心引入新引用。
    if (history !== historyLoader.state.data) history = historyLoader.state.data;
    historyError = historyLoader.state.error;
    acceptedKey = historyLoader.state.acceptedKey;
  }
  const runtime = $derived(status?.runtime);
  const day = $derived(dateKey(now, timeZone));
  const effectiveRange = $derived(page === "devices" ? "day" : range);
  const effectiveVendor = $derived(page === "devices" ? "all" : vendor);
  const plan = $derived(periodBounds(effectiveRange, day, customStart, customEnd, timeZone));
  const start = $derived(plan.start);
  const end = $derived(plan.end);
  const deviceName = $derived(status?.serverName || "当前设备");
  const queryKey = $derived(JSON.stringify([plan.previousStart, plan.end]));
  let acceptedKey = $state(untrack(() => initialHistory !== null ? queryKey : ""));
  const quotaEnabled = $derived(settings?.preferences.quotaFetchEnabled !== false);
  const enabledTools = $derived(dashboardItems(settings?.preferences));
  const visibleHistory = $derived(history ? history.filter(bucket => isDashboardVendorVisible(bucket.vendor, enabledTools)) : null);
  $effect(() => { if (vendor !== "all" && !isDashboardVendorVisible(vendor, enabledTools)) vendor = "all"; });
  const ready = $derived(history !== null && acceptedKey === queryKey);
  const unavailable = $derived(historyError || (!report && !loading ? "等待首轮采集" : ""));
  const buckets = $derived(filterUsage(visibleHistory ?? [], "all", start, Math.min(end, now.getTime() + 1)).filter(bucket => effectiveVendor === "all" || sourceId(bucket.vendor) === effectiveVendor));
  const previousBuckets = $derived(filterUsage(visibleHistory ?? [], "all", plan.previousStart, start).filter(bucket => effectiveVendor === "all" || sourceId(bucket.vendor) === effectiveVendor));
  const totals = $derived(sumTokens(buckets));
  const hitRate = $derived(cacheHitRate(buckets));
  const cost = $derived(costSummary(buckets));
  let speeds = $state.raw<UsageSpeedBucket[]>([]);
  const visibleSpeeds = $derived(speeds.filter(item => isDashboardVendorVisible(item.vendor, enabledTools)));
  let speedError = $state("");
  $effect(() => {
    const currentHistory = history;
    const key = queryKey;
    if ((page !== "usage" && page !== "devices") || !mounted || !ready || !currentHistory || unavailable) { speeds = []; return; }
    const since = new Date(plan.previousStart).toISOString();
    const until = new Date(plan.end).toISOString();
    let disposed = false;
    speeds = []; speedError = "正在读取会话速度…";
    void ipc.usageSpeeds(since, until).then(result => {
      if (!disposed && key === queryKey) { speeds = result; speedError = ""; }
    }).catch(reason => {
      if (!disposed && key === queryKey) speedError = `速度读取失败：${String(reason)}`;
    });
    return () => { disposed = true; };
  });
  const tokenLabel = $derived(page === "overview" ? formatOverviewTokens : formatThousands);
  const costTooltip = $derived(costDescription(cost, page === "overview" ? formatOverviewTokens : undefined));
  const donutTotalLabel = $derived(ready && !unavailable ? tokenLabel(totals.total) : "—");
  const previous = $derived(sumTokens(previousBuckets));
  const period = $derived(effectiveRange === "custom" ? `${customStart} — ${customEnd}` : effectiveRange === "week" ? "7 天" : effectiveRange === "month" ? "30 天" : day === dateKey(now, timeZone) ? "今天" : day);
  const compareLabel = $derived(effectiveRange === "day" ? day === dateKey(now, timeZone) ? "较昨日" : "较前一日" : `较前 ${plan.days} 天`);
  const agents = $derived.by(() => {
    const list = new Map((runtime?.agents ?? [])
      .filter(agent => agent.detected && isDashboardVendorVisible(agent.vendor, enabledTools))
      .map(agent => [agent.vendor, agent.displayName]));
    for (const item of [...(report?.usage ?? []), ...(report?.quotas ?? [])]) {
      if (isDashboardVendorVisible(item.vendor, enabledTools) && !list.has(item.vendor)) {
        list.set(item.vendor, vendorName(runtime?.agents, item.vendor));
      }
    }
    return [...list].map(([vendor, name]) => ({ vendor, name }));
  });
  const visibleSourceIds = $derived(new Set([
    ...agents.map(agent => sourceId(agent.vendor)),
    ...(report?.accounts ?? []).filter(item => isDashboardVendorVisible(item.vendor, enabledTools)).map(item => sourceId(item.vendor)),
    ...(visibleHistory ?? []).map(item => sourceId(item.vendor)),
  ]));
  const visibleSources = $derived(sources.filter(source => visibleSourceIds.has(source.id)));
  $effect(() => {
    if (usagePage && page !== "devices" && ready && !unavailable && vendor !== "all" && !visibleSourceIds.has(vendor)) vendor = "all";
  });
  const trendSeries = $derived(effectiveVendor === "all"
    ? { name: visibleSources.length > 0 ? visibleSources.map(source => source.name).join(" + ") : "全部来源", color: "var(--dash-blue)" }
    : sources.find(source => source.id === effectiveVendor)!);
  const modelColors = ["var(--dash-blue)", "var(--dash-model-violet)", "var(--dash-model-green)", "var(--dash-claude)", "var(--dash-model-teal)"];
  const rankedModels = $derived(ready && !unavailable ? modelRows(buckets).filter(row => row.total > 0).map((row, index) => ({ ...row, name: row.model, color: modelColors[index % modelColors.length] })) : []);
  const distribution = $derived(!ready || unavailable ? [] : page === "overview"
    ? (ready && !unavailable ? sourceRows(buckets.map(bucket => bucket.vendor === "codex" ? { ...bucket, vendor: "gpt" } : bucket)).filter(row => row.total > 0).map(row => ({ ...row, vendor: row.id, color: row.id === "gpt" ? "var(--dash-blue)" : row.color })) : [])
    : sourceRows(buckets).filter(row => page === "devices" ? ready && !unavailable && row.total > 0 : visibleSourceIds.has(row.id)).map(row => ({ ...row, vendor: row.id })));
  let hoveredDistribution = $state<string | null>(null);
  const activeDistribution = $derived(distribution.find(row => row.id === hoveredDistribution));
  $effect(() => { distribution; hoveredDistribution = null; });
  function fitTokenValue(node: HTMLElement, _value: string) {
    const container = node.parentElement!;
    function fit() {
      if (!node.isConnected || !container.clientWidth) return;
      // 先测量原字号的真实宽度，再缩入容器安全区域，保留完整标签。
      node.style.removeProperty("font-size");
      const available = container.clientWidth - 2;
      // 系统字体在不同字号下的字宽并非完全等比，缩小后再次核对。
      for (let attempt = 0; attempt < 4; attempt++) {
        const width = node.getBoundingClientRect().width;
        if (width <= available) break;
        const fontSize = parseFloat(getComputedStyle(node).fontSize);
        node.style.fontSize = `${fontSize * available / width * .99}px`;
      }
    }
    let frame = 0;
    let observedWidth = -1;
    let disposed = false;
    function schedule() {
      if (disposed) return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    }
    // 字号也会改变父容器高度；仅响应宽度变化，并在下一帧调整，避免观察器反馈循环。
    const observer = new ResizeObserver(() => {
      if (container.clientWidth === observedWidth) return;
      observedWidth = container.clientWidth;
      schedule();
    });
    observer.observe(container);
    return {
      update: () => { void tick().then(schedule); },
      destroy: () => { disposed = true; observer.disconnect(); cancelAnimationFrame(frame); },
    };
  }
  function showDistribution(event: PointerEvent) {
    if (!(event.currentTarget instanceof SVGSVGElement) || !ready || unavailable || !totals.total) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    const x = (event.clientX - bounds.left) * 160 / bounds.width - 80;
    const y = (event.clientY - bounds.top) * 160 / bounds.height - 80;
    const radius = Math.hypot(x, y);
    hoveredDistribution = null;
    if (radius < 53.5 || radius > 76.5) return;
    // 从顶部顺时针定位实际扇区；圆心、圆环外和分隔缝不显示提示。
    const position = ((Math.atan2(y, x) + Math.PI / 2 + Math.PI * 2) % (Math.PI * 2)) / (Math.PI * 2) * 100;
    let offset = 0;
    for (const row of distribution) {
      const share = row.total / totals.total * 100;
      const painted = row.total === totals.total ? share : Math.max(.01, share - .5);
      if (share > 0 && position >= offset && position < offset + painted) { hoveredDistribution = row.id; return; }
      offset += share;
    }
  }
  const deviceState = $derived(error === connectionError ? "连接异常" : runtime ? runtime.started ? "在线" : "未运行" : "状态未知");
  const allCards = $derived(agents
    .filter(agent => ["codex", "claude", "antigravity"].includes(agent.vendor) || (currentQuotas[agent.vendor]?.length ?? 0) > 0 || accountLabel(report?.accounts ?? [], agent.vendor) !== null || Boolean(report?.notices[agent.vendor]))
    .map(agent => ({
      ...agent, label: accountLabel(report?.accounts ?? [], agent.vendor), quotas: currentQuotas[agent.vendor] ?? [],
      thresholds: ruleThresholds(settings?.preferences, report?.accounts ?? [], agent.vendor, runtime?.quotaThresholds ?? []),
      tokens: report ? todayTokens(report.usage, agent.vendor, now, timeZone) : null,
    })));
  const zone = $derived(`${effectiveTimeZone(timeZone)} · ${timeZoneLabel(now, timeZone)}`);
  let dashboardSlots = $state<SlotEntry[]>(untrack(() => initialDashboardSlots));
  const pluginTabId = (entry: SlotEntry) => `plugin:${entry.pluginId}:${entry.contribution.id}`;
  const navigation = $derived([
    { id: "overview", icon: "home", label: "总览" },
    { id: "usage", icon: "chart", label: "使用分析" },
    { id: "annual", icon: "sparkles", label: "年度总结" },
    { id: "devices", icon: "computer", label: "设备管理" },
    ...dashboardSlots.map(entry => ({
      id: pluginTabId(entry),
      icon: entry.contribution.icon || "layers",
      label: entry.contribution.title,
    })),
  ]);
  const activePluginTab = $derived(dashboardSlots.find(entry => pluginTabId(entry) === page) ?? null);
  const activePage = $derived(["overview", "usage", "annual", "devices"].includes(page) || activePluginTab ? page : "overview");
  const usagePage = $derived(["overview", "usage", "devices"].includes(activePage));
  $effect.pre(() => {
    if (page !== activePage) page = activePage;
  });
  const metricNames = ["总 Token", "输入 Token", "输出 Token", "缓存命中", "缓存写入"];
  const metricKeys: UsageMetric[] = ["total", ...tokenFields];
  function selectRange(value: string) {
    if (value === "custom") { draftStart = customStart; draftEnd = customEnd; dateError = ""; customDialog.showModal(); }
    else { range = value as DashboardRange; }
  }
  function applyCustom(event: SubmitEvent) {
    event.preventDefault();
    try {
      periodBounds("custom", day, draftStart, draftEnd, timeZone);
      if (draftEnd > dateKey(now, timeZone)) throw new Error("结束日期不能晚于今天");
      customStart = draftStart; customEnd = draftEnd; range = "custom"; dateError = ""; customDialog.close();
    } catch (cause) { dateError = cause instanceof Error ? cause.message : String(cause); }
  }
  let lastRange = "";
  $effect(() => {
    if (!mounted || !usagePage || !report) return;
    const key = queryKey;
    const reason = lastRange !== key ? "range" : retry !== lastHistoryRetry ? "retry" : "report";
    lastHistoryRetry = retry;
    lastRange = key;
    if (reason !== "report") historyError = "";
    void historyLoader.load(key, new Date(plan.previousStart).toISOString(), new Date(plan.end).toISOString(), reason).then(syncHistory);
  });
  let reconnect: () => Promise<void> = async () => {};
  async function act(label: string, command: () => Promise<void>): Promise<void> {
    if (pending) return;
    pending = label;
    error = null;
    try { await command(); if (label !== "预警推送") status = await ipc.status(); }
    catch (cause) { error = `${label}失败：${cause instanceof Error ? cause.message : String(cause)}`; }
    finally { pending = null; }
  }

  onMount(() => {
    mounted = true;
    let disposed = false;
    let reportVersion = 0;
    let statusVersion = 0;
    let settingsVersion = 0;
    let slotsVersion = 0;
    const listeners: UnlistenFn[] = [];
    const keep = (off: UnlistenFn) => disposed ? off() : listeners.push(off);
    async function loadDashboardSlots() {
      if (!context.listSlot) return;
      const version = ++slotsVersion;
      try {
        const entries = await context.listSlot("dashboard");
        if (!disposed && version === slotsVersion) dashboardSlots = entries;
      } catch {
        // 保留已加载页签，待下次插件或设置变更重试。
      }
    }
    const applySettings = (value: Awaited<ReturnType<typeof ipc.desktopSettings>>) => {
      settings = value;
      const next = value.preferences.timeZone;
      timeZone = next;
      now = new Date();
      settingsError = "";
      void loadDashboardSlots();
    };
    async function loadSettings() {
      const version = settingsVersion;
      try {
        const next = await ipc.desktopSettings();
        if (!disposed && version === settingsVersion) applySettings(next);
      } catch { if (!disposed) settingsError = "读取应用设置失败，重新打开窗口可重试。"; }
    }
    void (async () => {
      try {
        keep(await ipc.onDesktopSettings(next => { if (!disposed) { settingsVersion++; applySettings(next); } }));
        keep(await ipc.onPluginsChanged(() => { if (!disposed) void loadDashboardSlots(); }));
        keep(await ipc.onWindowFocus(() => { void loadSettings(); void loadDashboardSlots(); }));
        await Promise.all([loadSettings(), loadDashboardSlots()]);
      } catch { if (!disposed) settingsError = "订阅应用设置失败，重新打开窗口可重试。"; }
    })();
    const timer = setInterval(() => now = new Date(), 30000);
    let reportStop: UnlistenFn | undefined;
    let statusStop: UnlistenFn | undefined;
    let connecting = false;
    reconnect = async () => {
      if (connecting || disposed) return;
      connecting = true;
      try {
        if (!reportStop) {
          reportStop = await ipc.onReport(next => {
            if (!disposed) { reportVersion++; desktopReport = next; loading = false; now = new Date(); }
          });
          keep(reportStop);
        }
        if (disposed) return;
        if (!statusStop) {
          statusStop = await ipc.onStatus(next => {
            if (!disposed) { statusVersion++; status = next; }
          });
          keep(statusStop);
        }
        if (disposed) return;
        const rv = reportVersion, sv = statusVersion;
        const [snapshot, state] = await Promise.all([ipc.reportSnapshot(), ipc.status()]);
        if (!disposed) {
          if (rv === reportVersion) desktopReport = snapshot;
          if (sv === statusVersion) status = state;
          error = null;
        }
      } catch { if (!disposed) error = connectionError; }
      finally { connecting = false; if (!disposed) loading = false; }
    };
    void reconnect();
    return () => { mounted = false; disposed = true; clearInterval(timer); listeners.forEach(off => off()); };
  });
</script>

{#snippet refreshControls()}
  <button disabled={pending !== null || !runtime?.started} aria-busy={pending === "刷新"} onclick={() => void act("刷新", async () => { await ipc.refresh(); retry++; })}><span class:spinning={pending === "刷新"}><Icon name="refresh" size={16}/></span>{pending === "刷新" ? "刷新中…" : "刷新"}</button>
{/snippet}

{#snippet usageMetrics()}
      <section class="metrics" aria-label="Token 汇总" style={`--metric-columns:${metricKeys.length + 2}`}>{#each metricKeys as field}
        {@const index = metricKeys.indexOf(field)}
        {@const value = ready && !unavailable ? tokenLabel(totals[field]) : null}
        {@const change = changeRate(totals[field], previous[field], ready && !unavailable && previousBuckets.length > 0)}
        <div class="metric metric-{field}" class:total={field === "total"}><div class="metric-icon"><Icon name={["layers","download","upload","database","file"][index]} size={23}/></div><div class="metric-value"><span>{metricNames[index]}</span><strong use:fitTokenValue={value ?? "—"} title={value ?? undefined}>{value ?? "—"}</strong>{#if page !== "devices"}<small class="comparison" title={`${change.description}；当前累计用量与上一完整期间比较`}><b class:up={change.direction === "up"} class:down={change.direction === "down"}>{change.direction === "up" ? "↑" : change.direction === "down" ? "↓" : ""} {change.text}</b><span>{change.direction === "unknown" ? "暂无对比" : compareLabel}</span></small>{/if}</div></div>
      {/each}
        <div class="metric metric-hit-rate"><div class="metric-icon"><Icon name="chart" size={23}/></div><div class="metric-value"><span>缓存命中率</span><strong title="缓存读取 ÷（输入＋缓存读取＋缓存写入）">{ready && !unavailable ? `${(hitRate * 100).toFixed(1)}%` : "—"}</strong><small class="metric-note">按输入 Token 计算</small></div></div>
        <div class="metric metric-cost"><div class="metric-icon"><Icon name="document" size={23}/></div><div class="metric-value"><span>总成本</span><strong use:fitTokenValue={ready && !unavailable ? costLabel(cost, true) : "—"} title={costTooltip}>{ready && !unavailable ? costLabel(cost, true) : "—"}</strong><small class="metric-note" title={costTooltip}>{cost.unpricedTokens ? cost.pricedTokens ? "部分模型未定价" : "暂无模型价格" : "USD · 估算成本"}</small></div></div>
      </section>
{/snippet}

{#snippet usageCharts()}
      <div class="charts" class:overview-charts={page === "overview"}><section class="panel trend" aria-labelledby="trend-heading"><div class="chart-heading"><h2 id="trend-heading">用量趋势</h2><div class="metric-tabs segmented-control" role="group" aria-label="趋势统计维度">{#each metricKeys as field,index}<button class:selected={metric === field} aria-pressed={metric === field} onclick={() => metric = field}>{index === 0 ? "Token" : tokenLabels[index - 1]}</button>{/each}</div></div>
        {#if ready && !unavailable}<UsageTrend {timeZone} {buckets} {start} {end} {metric} compactTokens={page === "overview"} series={page === "usage" ? trendSeries : null}/>{:else}<div class="chart-empty">{unavailable || "正在读取历史用量…"}</div>{/if}
        <div class="legend">{#each page === "usage" ? [trendSeries] : visibleSources as source}<span><i style:background={source.color}></i>{source.name}</span>{/each}</div>
      </section>
      {#if page === "overview"}<div class="activity-card"><TokenActivity {context} today={day} {timeZone} {vendor} allowedVendors={enabledTools} refreshKey={desktopReport}/></div>{/if}
      {#if page === "overview"}<section class="panel current-quota" aria-labelledby="quota-heading"><div class="chart-heading"><h2 id="quota-heading">当前额度</h2></div>
        <div class="current-quota-list">{#if !quotaEnabled}<p class="empty-state" role="status">{quotaFetchDisabledMessage}</p>{:else}{#each allCards as card (card.vendor)}<DashboardQuota compact vendor={card.vendor} name={card.name} account={card.label} quotas={card.quotas} thresholds={card.thresholds} tokens={card.tokens} notice={report?.notices[card.vendor]} {now} {timeZone} staleAfterSeconds={runtime?.staleAfterSeconds}/>{:else}<p class="empty-state">暂无已采集额度</p>{/each}{/if}</div>
      </section>{/if}
      <section class="panel composition" aria-labelledby="composition-heading">
        <div class="chart-heading"><h2 id="composition-heading">{page === "devices" ? "来源用量分布" : "模型用量分布"}</h2></div>
        <div class="composition-content">
          <div class="donut">
            <svg viewBox="0 0 160 160" role="img" aria-label="各模型来源的 Token 占比" onpointerenter={showDistribution} onpointermove={showDistribution} onpointerleave={() => hoveredDistribution = null}>
              <circle class="donut-track" cx="80" cy="80" r="65"/>
              {#each distribution as row,index}
                {@const share = totals.total ? row.total / totals.total * 100 : 0}
                {@const offset = totals.total ? distribution.slice(0,index).reduce((sum,item) => sum + item.total,0) / totals.total * 100 : 0}
                {#if share > 0}<circle cx="80" cy="80" r="65" pathLength="100" stroke={row.color} stroke-dasharray={row.total === totals.total ? undefined : `${Math.max(.01,share - .5)} ${100 - Math.max(.01,share - .5)}`} stroke-dashoffset={row.total === totals.total ? undefined : -offset} transform="rotate(-90 80 80)"/>{/if}
              {/each}
            </svg>
            <div class="donut-label"><strong use:fitTokenValue={donutTotalLabel}>{donutTotalLabel}</strong><span>总 Token</span></div>
            {#if activeDistribution}
              <div class="donut-tooltip" role="tooltip"><span><i style:background={activeDistribution.color}></i>{activeDistribution.name}</span><strong>{tokenLabel(activeDistribution.total)} Token</strong></div>
            {/if}
          </div>
          <div class="composition-legend">
            {#each distribution as row}
              <div class="composition-row"><span title={row.name}><i style:background={row.color}></i><span class="distribution-name">{row.name}</span></span><span>{ready && !unavailable ? `${totals.total ? (row.total / totals.total * 100).toFixed(1) : "0.0"}%` : "—"}</span></div>
            {:else}<p class="empty-state">{unavailable || (!ready ? "正在读取历史用量…" : "该时间范围暂无模型用量")}</p>{/each}
          </div>
        </div>
      </section>
      </div>
{/snippet}

<div class="dashboard" class:overview={page === "overview"} class:device-page={page === "devices"} class:overview-style={page === "overview" || page === "devices"}>
  <aside><div class="brand"><span class="logo" style={`mask-image:url('${logo}')`}></span><strong>QuotaNest</strong></div>
    <nav aria-label="主导航">{#each navigation as item (item.id)}<button class:active={page === item.id} aria-label={item.label} aria-current={page === item.id ? "page" : undefined} onclick={() => page = item.id}><Icon name={item.icon}/><span>{item.label}</span></button>{/each}</nav>
    <div class="sidebar-bottom"><button class="settings-card" aria-label="设置" disabled={pending !== null} onclick={() => void act("设置", ipc.openSettings)}><Icon name="settings"/><span>设置</span></button><p class="app-version" aria-label="软件版本">v{appVersion}</p></div>
  </aside>
  <main aria-busy={loading}>
    <header class="page-header"><div><h1>{activePage === "overview" ? "额度与用量" : navigation.find(item => item.id === activePage)?.label}</h1>{#if usagePage && activePage !== "devices"}<p>多设备 · 一站式 AI 用量管理</p>{:else if activePage === "annual"}<p>本地隐私聚合 · 年度 Token 汇总与高清卡片导出</p>{/if}</div>
      {#if usagePage && activePage !== "devices"}<div class="header-meta"><span>Token {updatedLabel(report?.generatedAt,true,timeZone)}</span><span class="meta-divider" aria-hidden="true">|</span><span title="应用统计时区">{zone}</span></div>{/if}
    </header>
    {#if error}<div class="alert" role="alert">{error}<button disabled={pending !== null} onclick={() => void reconnect()}>重试</button></div>{/if}
    {#if settingsError}<p class="alert" role="alert">{settingsError}</p>{/if}
    {#if historyError && usagePage}<div class="alert" role="alert">{historyError}<button onclick={() => retry++}>重试历史查询</button></div>{/if}
    {#if usagePage && page !== "devices"}<div class="filters"><div class="source-filters"><div class="segmented agents segmented-control" role="group" aria-label="筛选模型来源"><button class:selected={vendor === "all"} aria-pressed={vendor === "all"} onclick={() => vendor = "all"}>{page === "overview" ? "全部平台" : "全部模型"}</button>{#each visibleSources as source}<button class:selected={vendor === source.id} aria-pressed={vendor === source.id} onclick={() => vendor = source.id}>{source.name}</button>{/each}</div></div>
      <div class="scope-filters"><div class="device-picker"><ChoicePicker compact id="dashboard-device" label="筛选设备" value={device} options={[{ value: "all", label: "所有设备" }, { value: "local", label: `${deviceName}（本机）` }]} onchange={value => { if (value) device = value; }}/></div><div class="segmented periods segmented-control" role="group" aria-label="统计时间范围">{#each [{id:"day",label:"今天"},{id:"week",label:"7 天"},{id:"month",label:"30 天"},{id:"custom",label:"自定义"}] as item}<button class:selected={range === item.id} aria-pressed={range === item.id} onclick={() => selectRange(item.id)}>{item.label}</button>{/each}</div>{@render refreshControls()}</div>
    </div>{/if}
    {#if page === "devices"}
      <section class="panel device-list" aria-labelledby="device-list-heading">
        <h2 id="device-list-heading">设备列表</h2>
        <div class="device-grid"><article class="device-card" aria-label={`${deviceName}，本机，已选择`}>
          <div class="device-icon"><Icon name="computer" size={30}/></div>
          <div class="device-card-body"><div class="device-name"><h3>{deviceName}</h3><span class="local-badge">本机</span></div>
            <p class="device-status" class:online={deviceState === "在线"}><i></i>{deviceState}</p>
            <div class="device-tokens"><span>今日 Token</span><strong use:fitTokenValue={donutTotalLabel} title={ready && !unavailable ? formatThousands(totals.total) : undefined}>{ready && !unavailable ? formatThousands(totals.total) : "—"}</strong></div>
          </div><span class="device-selected" aria-label="已选择">✓</span>
        </article></div>
      </section>
      <section class="panel device-overview" aria-labelledby="device-overview-heading">
        <div class="device-overview-heading"><h2 id="device-overview-heading">数据总览</h2><span>更新于 {clockLabel(report?.generatedAt, true, timeZone) ?? "—"}</span></div>
        {@render usageMetrics()}
        {@render usageCharts()}
        <DashboardDetails {context} {buckets} speeds={visibleSpeeds} {speedError} device={deviceName} {period} {ready} {unavailable} bind:group={deviceDetailGroup} scopeKey={JSON.stringify(["devices",start,end,deviceName])} exportPeriod={`${plan.first} 00:00 至 ${plan.last} 24:00；时区 ${effectiveTimeZone(timeZone)}；截至 ${now.toISOString()}`}/>
      </section>
    {:else if usagePage}
      {@render usageMetrics()}
      {@render usageCharts()}
      {#if page === "overview"}<div class="overview-panels">
        <section class="panel model-ranking"><div class="chart-heading"><h2>按模型查看</h2></div><div class="ranking-table-scroll"><table class="ranking-table" aria-label="按模型查看用量"><thead><tr><th scope="col">模型</th><th scope="col" class="numeric">{period === "今天" ? "今日 Token" : "区间 Token"}</th><th scope="col" class="numeric">占比</th></tr></thead><tbody>
          {#each rankedModels as row}<tr><td><button class="ranking-name" aria-label={`查看 ${row.name} 用量`} title={`${sourceName(row.vendor)} · ${row.name}；查看该来源用量明细`} onclick={() => { vendor = sourceId(row.vendor); detailGroup = "model"; page = "usage"; }}><SourceLogo vendor={row.vendor}/><span>{row.name}</span></button></td><td class="numeric">{formatOverviewTokens(row.total)}</td><td><div class="share-cell"><span class="rank-track"><span style:width={`${row.total / totals.total * 100}%`} style:background={row.color}></span></span><span class="rank-share">{(row.total / totals.total * 100).toFixed(1)}%</span></div></td></tr>
          {:else}<tr><td colspan="3" class="empty-state">{unavailable || (!ready ? "正在读取历史用量…" : "该时间范围暂无模型用量")}</td></tr>{/each}
        </tbody></table></div></section>
        <section class="panel model-ranking device-ranking"><div class="chart-heading"><h2>按设备查看</h2></div><div class="ranking-table-scroll"><table class="ranking-table" aria-label="按设备查看用量"><thead><tr><th scope="col">设备</th><th scope="col" class="numeric">{period === "今天" ? "今日 Token" : "区间 Token"}</th><th scope="col" class="numeric">占比</th></tr></thead><tbody><tr><td><button class="ranking-name" aria-label={`查看设备 ${deviceName} 用量`} title={deviceName} onclick={() => { device = "local"; page = "usage"; detailGroup = "device"; }}><Icon name="computer" size={20}/><span>{deviceName}</span></button></td><td class="numeric">{donutTotalLabel}</td><td><div class="share-cell"><span class="rank-track"><span style:width={ready && !unavailable && totals.total ? "100%" : "0%"} style:background="var(--dash-blue)"></span></span><span class="rank-share">{ready && !unavailable ? totals.total ? "100%" : "0%" : "—"}</span></div></td></tr></tbody></table></div></section>
      </div>{/if}
      {#if page !== "overview"}<DashboardDetails {context} {buckets} speeds={visibleSpeeds} {speedError} device={deviceName} {period} {ready} {unavailable} bind:group={detailGroup} scopeKey={JSON.stringify([start,end,vendor,device])} exportPeriod={`${plan.first} 00:00 至 ${plan.last} 24:00；时区 ${effectiveTimeZone(timeZone)}；截至 ${now.toISOString()}`}/>{/if}
    {:else if activePage === "annual"}
      <AnnualSummary {context} {timeZone} refreshKey={desktopReport} initialSummary={initialAnnualSummary} initialYear={Number(day.slice(0, 4))}/>
    {:else if activePluginTab}
      {#key pluginTabId(activePluginTab)}
        <PluginSlots {context} slot="dashboard" filter={{ pluginId: activePluginTab.pluginId, contributionId: activePluginTab.contribution.id }}/>
      {/key}
    {/if}
  </main>
  <dialog bind:this={customDialog} aria-labelledby="custom-title"><form onsubmit={applyCustom}><div class="dialog-head"><h2 id="custom-title">自定义时间范围</h2><button type="button" aria-label="关闭自定义时间范围" onclick={() => customDialog.close()}><Icon name="close" size={18}/></button></div><p class="muted">按应用时区统计，最多 183 天；与之前等长区间比较。</p>
    <DatePicker id="custom-start" label="开始日期" bind:value={draftStart} max={day} today={day}
      onchange={value => { if (value > draftEnd) draftEnd = value; }}/>
    <DatePicker id="custom-end" label="结束日期" bind:value={draftEnd} max={day} today={day}
      onchange={value => { if (value < draftStart) draftStart = value; }}/>
    {#if dateError}<p class="alert" role="alert">{dateError}</p>{/if}<div class="dialog-actions"><button type="button" onclick={() => customDialog.close()}>取消</button><button class="primary" type="submit">应用</button></div></form></dialog>
</div>

<style>
  .dashboard { --choice-bg: var(--dash-panel); --choice-panel: var(--dash-panel); }
  .dashboard { --dash-primary: var(--accent); --dash-blue: #438cff; --dash-claude: #fb8b2d; --dash-orange: #bd660c; --dash-panel: var(--surface); --dash-bg: var(--surface); --dash-sidebar: var(--settings-sidebar-bg); --dash-tint: var(--action-bg); --dash-metric-gray: var(--bg); color: var(--fg); background: var(--dash-bg); display: grid; grid-template-columns: 178px minmax(0,1fr); height: 100vh; font-size: 13px; }
  aside { padding: 25px 10px 24px; display: flex; flex-direction: column; min-height: 0; background: var(--dash-sidebar); border-right: 1px solid var(--line); }
  .brand { display: flex; align-items: center; gap: 12px; margin: 0 10px 27px; font-size: 18px; letter-spacing: -.5px; }
  .logo { width: 29px; height: 29px; background: var(--dash-primary); mask-size: contain; mask-position: center; mask-repeat: no-repeat; flex: none; }
  nav { display: grid; gap: 12px; }
  button { display: inline-flex; align-items: center; justify-content: center; gap: 8px; border: 1px solid var(--line); border-radius: 6px; padding: 7px 12px; background: var(--dash-panel); font-size: 12px; line-height: 1.25; transition: background 120ms ease,color 120ms ease; color: inherit; }
  button:hover:not(:disabled) { background: var(--hover); } button:active:not(:disabled) { background: var(--active); }
  button:focus-visible { outline: 2px solid var(--dash-primary); outline-offset: 3px; } button:disabled { opacity: .45; cursor: default; }
  aside button { justify-content: flex-start; width: 100%; border: 0; padding: 9px 20px; gap: 18px; font-size: 14px; text-align: left; position: relative; background: transparent; min-height: 38px; }
  nav .active { color: var(--dash-primary); background: var(--dash-tint); font-weight: 650; } nav .active::before { content: ""; position: absolute; left: 0; top: 1px; bottom: 1px; width: 3px; border-radius: 3px; background: var(--dash-primary); }
  .sidebar-bottom { margin-top: auto; padding-top: 25px; } .sidebar-bottom .settings-card { width: calc(100% - 12px); min-height: 52px; margin-inline: 6px; padding: 12px 14px; gap: 12px; border: 1px solid var(--line); border-radius: 9px; background: var(--dash-panel); font-weight: 600; } .sidebar-bottom .settings-card:hover:not(:disabled) { border-color: var(--dash-primary); background: var(--dash-tint); }
  .app-version { margin: 10px 6px 0; color: var(--fg-muted); font-size: 12px; line-height: 1.5; text-align: center; }
  main { padding: 24px 26px 20px; overflow: auto; min-width: 0; scrollbar-width: thin; }
  .page-header { display: flex; justify-content: space-between; align-items: flex-start; gap: 16px; margin-bottom: 20px; }
  h1 { font-size: 27px; line-height: 1.25; margin: 0; letter-spacing: -.7px; font-weight: 750; } .page-header p { margin: 4px 0 0; font-size: 12px; color: var(--fg-muted); letter-spacing: .3px; }
  .filters { display: flex; align-items: center; justify-content: space-between; gap: 10px; margin-bottom: 20px; flex-wrap: wrap; }
  .source-filters,.scope-filters { display: flex; align-items: center; gap: 10px; } .scope-filters { flex-wrap: wrap; } .scope-filters .device-picker { width: 123px; }
  .segmented button { min-width: 69px; padding: 8px 13px; }
  .periods button { min-width: 64px; }
  .panel { border: 1px solid var(--line); border-radius: 7px; background: var(--dash-panel); min-width: 0; }
  .metrics { display: grid; grid-template-columns: repeat(var(--metric-columns),minmax(0,1fr)); gap: 12px; margin-bottom: 12px; } .metric { display: flex; align-items: flex-start; gap: 8px; min-width: 0; padding: 19px 12px 16px; border: 1px solid var(--line); border-radius: 7px; background: var(--bg); min-height: 106px; }
  .metric-icon { display: grid; place-items: center; flex: none; width: 30px; height: 34px; border-radius: 11px; background: color-mix(in srgb,var(--dash-primary) 6%,transparent); color: var(--dash-primary); } .metric-output .metric-icon { color: #8951db; background: color-mix(in srgb,#8951db 7%,transparent); } .metric-cacheRead .metric-icon { color: #16a0ad; background: color-mix(in srgb,#16a0ad 7%,transparent); } .metric-cacheWrite .metric-icon { color: var(--fg-muted); background: var(--dash-metric-gray); }
  .metric-value { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 4px; } .metric-value > span { font-size: 12px; font-weight: 550; white-space: nowrap; } .metric strong { font-size: clamp(19px,1.65vw,26px); font-weight: 750; line-height: 1.2; letter-spacing: -.5px; white-space: nowrap; width: max-content; font-variant-numeric: tabular-nums; }
  .comparison, .metric-note { display: flex; align-items: center; gap: 12px; margin-top: 5px; color: var(--fg-muted); font-size: 10px; white-space: nowrap; } .comparison b { font-size: 12px; font-weight: 650; } .up { color: #159775; } .down { color: #e34855; }
  h2 { font-size: 15px; line-height: 1.4; margin: 0; font-weight: 700; } .chart-heading { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 14px; } .muted { color: var(--fg-muted); font-size: 11px; }
  .charts { display: grid; grid-template-columns: minmax(0,1.7fr) minmax(345px,1fr); gap: 12px; } .trend,.composition { padding: 11px 13px 12px; } .chart-empty { height: 144px; display: grid; place-items: center; font-size: 12px; color: var(--fg-muted); padding: 16px; text-align: center; }
  .trend { display: flex; flex-direction: column; } .trend .chart-heading, .trend .legend { flex-shrink: 0; } .trend .chart-empty { flex: 1; }
  .metric-tabs button { padding: 4px 13px; font-size: 10px; }
  i { display: inline-block; width: 10px; height: 10px; border-radius: 4px; flex: none; } .legend { display: flex; justify-content: center; flex-wrap: wrap; gap: 18px; color: var(--fg-muted); font-size: 10px; margin-top: 6px; } .legend span,.composition-row>span:first-child { display: flex; align-items: center; gap: 7px; }
  .composition-content { display: flex; align-items: center; gap: 16px; min-height: 160px; } .donut { width: 155px; flex: none; position: relative; } .donut svg { width: 100%; display: block; } .donut circle { fill: none; stroke-width: 23; } .donut-track { stroke: var(--track); } .donut-label { position: absolute; inset: 22%; display: flex; align-items: center; justify-content: center; flex-direction: column; gap: 3px; pointer-events: none; } .donut-label strong { font-size: 14px; line-height: 1.2; font-weight: 750; letter-spacing: -.3px; white-space: nowrap; font-variant-numeric: tabular-nums; } .donut-label span { font-size: 10px; color: var(--fg-muted); white-space: nowrap; }
  .composition-legend { flex: 1; min-width: 0; } .composition-row { display: grid; grid-template-columns: minmax(62px,1fr) auto; gap: 7px; padding: 8px 0; font-size: 10px; } .composition-row>span:nth-child(2) { text-align: right; color: var(--fg-muted); }
  .overview-panels { display: grid; grid-template-columns: repeat(2,minmax(0,1fr)); gap: 12px; margin-top: 12px; align-items: stretch; }
  .model-ranking { display: flex; flex-direction: column; padding: 9px 10px; min-height: 211px; } .model-ranking .chart-heading { margin-bottom: 9px; }
  .rank-share { color: var(--fg-muted); text-align: right; font-variant-numeric: tabular-nums; min-width: 43px; }
  .rank-track { display: block; background: var(--track); border-radius: 4px; height: 6px; overflow: hidden; flex: 1; min-width: 45px; }
  .rank-track > span { display: block; height: 100%; border-radius: inherit; }
  .ranking-table-scroll { overflow-x: auto; }
  .ranking-table { table-layout: fixed; font-size: 12px; }
  .ranking-table th { background: var(--dash-metric-gray); font-size: 11px; border: 0; padding: 5px 10px; }
  .ranking-table th:first-child { width: 46%; border-radius: 5px 0 0 5px; }
  .ranking-table th:nth-child(2) { width: 23%; }
  .ranking-table th:last-child { border-radius: 0 5px 5px 0; }
  .ranking-table td { padding: 4px 10px; border: 0; border-bottom: 1px solid var(--line); height: 29px; }
  .ranking-table tr:last-child td { border-bottom: 0; }
  .ranking-table .numeric { text-align: right; font-variant-numeric: tabular-nums; }
  .ranking-name { display: flex; justify-content: flex-start; border: 0; background: transparent; padding: 0; min-width: 0; width: 100%; text-align: left; }
  .ranking-name span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .share-cell { display: flex; align-items: center; gap: 10px; }
  .distribution-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .donut-tooltip { position: absolute; bottom: calc(100% + 8px); left: 50%; transform: translateX(-50%); z-index: 2; display: grid; gap: 5px; padding: 9px 12px; border: 1px solid var(--line); border-radius: 6px; background: var(--dash-panel); color: var(--fg); box-shadow: 0 5px 18px #0002; font-size: 12px; white-space: nowrap; pointer-events: none; }
  .donut-tooltip span { display: flex; align-items: center; gap: 6px; }
  .donut-tooltip strong { font-variant-numeric: tabular-nums; font-weight: 600; }
  .empty-state { padding: 24px 12px; color: var(--fg-muted); text-align: center; } .alert { padding: 10px 12px; background: var(--action-bg); color: var(--danger); border-radius: 6px; margin-bottom: 12px; display: flex; justify-content: space-between; align-items: center; gap: 12px; }
  table { border-collapse: collapse; width: 100%; font-size: 12px; white-space: nowrap; } th,td { text-align: left; padding: 10px; border-top: 1px solid var(--line); } th { color: var(--fg-muted); font-weight: 550; }
  dialog { padding: 22px; background: var(--dash-panel); color: var(--fg); border: 1px solid var(--line); border-radius: 12px; width: 420px; max-width: 90vw; box-shadow: 0 24px 80px #0003; } dialog::backdrop { background: #101a3f55; } .dialog-head { display: flex; align-items: center; justify-content: space-between; gap: 24px; margin-bottom: 20px; } .dialog-head button { padding: 3px; border: 0; } .dialog-actions { display: flex; justify-content: flex-end; gap: 12px; margin-top: 24px; } .primary { background: var(--dash-primary); color: white; }
  .spinning { animation: spin 1s linear infinite; } @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .spinning { animation: none; } button { transition: none; } }
  @media (prefers-color-scheme: dark) { .dashboard { --dash-blue: #72a7ff; --dash-claude: #ffac62; --dash-orange: #ffba6b; } .primary { background: var(--accent-button); } .up { color: #5dd4aa; } .down { color: #ff8c92; } }
  @media (max-width: 1340px) { .metrics { grid-template-columns: repeat(4,minmax(0,1fr)); } .segmented button { min-width: 57px; padding-inline: 10px; } .scope-filters .device-picker { width: 110px; } .filters,.source-filters,.scope-filters { gap: 8px; } .metric { padding: 18px 10px; gap: 10px; } .metric-icon { width: 31px; height: 34px; } .metric strong { font-size: 21px; } .composition-content { gap: 10px; } .donut { width: 132px; } .metric-tabs button { padding-inline: 9px; } }
  @media (max-width: 1150px) { .page-header { flex-wrap: wrap; } .charts { grid-template-columns: minmax(0,1.5fr) minmax(300px,1fr); } .composition-row { grid-template-columns: 1fr 36px; padding-block: 5px; } .metric { gap: 8px; } .metric-icon { width: 26px; } .metric strong { font-size: 19px; } .metric-tabs button { padding-inline: 6px; } }
  @media (max-width: 1000px) { .dashboard { grid-template-columns: 150px minmax(0,1fr); } main { padding: 18px; } .brand { margin-inline: 6px; font-size: 16px; gap: 9px; } aside button { padding-inline: 15px; } .metrics { gap: 8px; grid-template-columns: repeat(3,minmax(0,1fr)); } .metric { padding: 14px; } .charts { grid-template-columns: 1fr; } .composition-content { justify-content: center; } .composition-legend { max-width: 360px; } .composition-row { grid-template-columns: 1fr 45px; padding: 9px 0; } }
  @media (max-width: 800px) { .dashboard { grid-template-columns: 140px minmax(0,1fr); } .metrics { grid-template-columns: repeat(2,minmax(0,1fr)); } .metric.total { grid-column: 1 / -1; } .overview-panels { grid-template-columns: 1fr; } .model-ranking { min-height: 170px; } .scope-filters { row-gap: 10px; } h1 { font-size: 25px; } }
  .overview { --dash-model-violet: #9d62f5; --dash-model-green: #4ba37d; --dash-model-teal: #259eaf; }
  .header-meta { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 12px; color: var(--fg-muted); font-size: 12px; padding-top: 3px; }
  .meta-divider { color: var(--line); }
  .scope-filters { gap: 10px; }
  .scope-filters > button { height: 38px; }
  .scope-filters > button > span { display: flex; }
  .segmented button { min-height: 36px; }
  .device-page .metrics { gap: 14px; margin-bottom: 16px; }
  .device-page .metric { min-height: 0; padding: 14px 12px; gap: 10px; }
  .device-page .metric-icon { width: 34px; height: 38px; }
  .device-page .metric-value { gap: 7px; }
  .device-page .metric strong { font-size: clamp(18px, 1.55vw, 25px); }
  .device-page .comparison { gap: 8px; }
  .overview-charts { grid-template-columns: repeat(4, minmax(0, 1fr)); grid-template-rows: auto minmax(185px, auto); gap: 14px; align-items: stretch; }
  .overview-charts .trend { grid-column: 1 / 4; grid-row: 1; min-height: 300px; }
  .activity-card { grid-column: 4; grid-row: 1; min-width: 0; }
  .overview-charts .current-quota { grid-column: 1 / 3; grid-row: 2; padding: 12px 15px; }
  .current-quota .chart-heading { margin-bottom: 2px; }
  .current-quota-list { display: grid; }
  .overview-charts .composition { grid-column: 3 / 5; grid-row: 2; }
  .overview-style .trend, .overview-style .composition { padding: 12px 15px; }
  .overview-style .chart-heading { gap: 10px; }
  .overview-style .trend .chart-heading { flex-wrap: wrap; }
  .overview-style .metric-tabs { margin-left: auto; }
  .overview-style .legend { margin-top: 6px; font-size: 11px; }
  .overview-style .composition-content { gap: 16px; min-height: 145px; }
  .overview-style .donut { width: 145px; }
  .overview-style .composition-legend { max-height: 170px; overflow-y: auto; }
  .overview-style .composition-row { grid-template-columns: minmax(0, 1fr) 48px; gap: 10px; padding: 8px 0; font-size: 12px; }
  .overview-style i { border-radius: 50%; }
  .overview .overview-panels { margin-top: 14px; gap: 14px; }
  .overview .model-ranking { padding: 10px 14px; min-height: 174px; }
  @media (prefers-color-scheme: dark) { .overview { --dash-model-violet: #bb8bff; --dash-model-green: #6dcca2; --dash-model-teal: #58c6d6; } }
  @media (max-width: 1200px) {
    .device-page .metric { flex-direction: column; padding: 14px; gap: 8px; }
    .device-page .metric-icon { width: 30px; height: 30px; }
    .overview-style .composition-content { gap: 10px; }
    .overview-style .donut { width: 120px; }
    .overview-style .composition-row { font-size: 11px; gap: 6px; }
  }
  @media (max-width: 1000px) {
    .device-page .metrics { grid-template-columns: repeat(3,minmax(0,1fr)); }
    .device-page .metric { flex-direction: row; min-height: 104px; }
    .overview-charts { grid-template-columns: minmax(0,1fr); grid-template-rows: auto; }
    .overview-charts .trend, .overview-charts .activity-card, .overview-charts .current-quota, .overview-charts .composition { grid-column: 1; grid-row: auto; }
    .overview .overview-panels { grid-template-columns: minmax(0,1fr); }
    .header-meta { justify-content: flex-start; }
  }
  @media (max-width: 800px) {
    aside button { gap: 10px; padding-inline: 12px; white-space: nowrap; }
    .overview main { padding: 18px; }
    .device-page .metrics { grid-template-columns: repeat(2,minmax(0,1fr)); }
    .device-page .metric.total { grid-column: 1 / -1; }
    .scope-filters { gap: 8px; }
    .scope-filters .device-picker { width: 110px; }
    .overview .ranking-table th:first-child { width: 42%; }
    .overview .ranking-table th:nth-child(2) { width: 25%; }
  }
  .device-list { padding: 14px 18px; margin-bottom: 16px; }
  .device-grid { display: grid; grid-template-columns: repeat(3,minmax(0,1fr)); gap: 14px; margin-top: 10px; }
  .device-card { display: flex; align-items: flex-start; gap: 15px; position: relative; padding: 16px; border: 1px solid var(--dash-primary); border-radius: 7px; background: var(--bg); box-shadow: inset 0 0 0 1px color-mix(in srgb,var(--dash-primary) 12%,transparent); }
  .device-icon { display: grid; place-items: center; flex: none; width: 38px; height: 38px; }
  .device-card-body { min-width: 0; flex: 1; }
  .device-name { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; padding-right: 16px; }
  .device-name h3 { margin: 0; font-size: 14px; overflow-wrap: anywhere; }
  .local-badge { font-size: 11px; color: var(--dash-primary); background: color-mix(in srgb,var(--dash-primary) 10%,transparent); border-radius: 4px; padding: 2px 8px; white-space: nowrap; }
  .device-status { display: flex; align-items: center; gap: 6px; color: var(--fg-muted); font-size: 11px; margin: 7px 0; }
  .device-status i { width: 7px; height: 7px; background: currentColor; }
  .device-status.online { color: #159775; }
  .device-tokens { min-width: 0; display: flex; flex-direction: column; gap: 2px; }
  .device-tokens span { color: var(--fg-muted); font-size: 11px; }
  .device-tokens strong { font-size: 20px; line-height: 1.2; font-variant-numeric: tabular-nums; white-space: nowrap; width: max-content; }
  .device-selected { position: absolute; right: 14px; top: 16px; display: grid; place-items: center; border-radius: 50%; width: 17px; height: 17px; background: var(--dash-primary); color: var(--dash-panel); font-size: 11px; }
  .device-overview { padding: 16px 18px; }
  .device-overview-heading { display: flex; align-items: baseline; flex-wrap: wrap; gap: 8px 16px; margin-bottom: 14px; }
  .device-overview-heading h2 { font-size: 18px; overflow-wrap: anywhere; }
  .device-overview-heading > span { color: var(--fg-muted); font-size: 11px; }
  .device-page .charts { grid-template-columns: minmax(0,1.4fr) minmax(300px,1fr); gap: 14px; --usage-trend-min-height: 175px; }
  .device-page .composition-content { min-height: 190px; }
  .device-page .donut { width: 160px; }
  @media (prefers-color-scheme: dark) { .device-status.online { color: #5dd4aa; } }
  @media (max-width: 1200px) { .device-grid { grid-template-columns: repeat(2,minmax(0,1fr)); } .device-page .donut { width: 130px; } }
  @media (max-width: 1000px) { .device-page .charts { grid-template-columns: minmax(0,1fr); } .device-page .composition-content { min-height: 155px; } }
  @media (max-width: 800px) { .device-grid { grid-template-columns: minmax(0,1fr); } .device-list,.device-overview { padding: 14px; } }
</style>
