<script lang="ts">
  // 托盘弹窗：头部、可选 Agent、历史用量与底部操作。
  //
  // 订阅 / 取初值、按设置选择 Agent、把报告与状态喂给 `lib/view.ts` 的纯函数、
  // 把按钮接到 `ipc.ts`。判定规则一概不在这里重写（阈值来自 status，标签来自 core）。
  import { onMount } from "svelte";
  import { untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import type { DesktopReport, DesktopStatus } from "../../../packages/plugin-sdk/src/host";
  type UnlistenFn = () => void;

  import AgentCard from "../../../packages/plugin-ui/src/AgentCard.svelte";
  import PopoverUsage from "./PopoverUsage.svelte";
  import CollapsibleSection from "../../../packages/plugin-ui/src/CollapsibleSection.svelte";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import { isPopoverVendorVisible, popoverDisplay, popoverItems, popoverQuotas } from "../../../packages/plugin-ui/src/lib/popover-display";
  import { quotaFetchDisabledMessage } from "../../../packages/plugin-ui/src/lib/settings-catalog";
  import { ruleThresholds } from "../../../packages/plugin-ui/src/lib/display-rules";
  import { initialSnapshot } from "../../../packages/plugin-ui/src/lib/initial-snapshot";
  let { context }: { context: PluginContext } = $props();
  const ipc = createHostClient(untrack(() => context));
  import { accountLabel, formatThousands, todayTokens, updatedLabel, quotaLevel, isStale, isUsageShareWindow, vendorName } from "../../../packages/plugin-ui/src/lib/view";

  let status = $state<DesktopStatus | null>(null);
  // `report` 事件与 `report_snapshot` 给的是「报告 + core 派生的当前账号窗口」。
  let snapshot = $state<DesktopReport | null>(null);
  const report = $derived(snapshot?.report ?? null);
  const currentQuotas = $derived(snapshot?.currentQuotas ?? {});
  let settings = $state<DesktopSettings | null>(null);
  const quotaEnabled = $derived(settings?.preferences.quotaFetchEnabled !== false);
  const timeZone = $derived(settings?.preferences.timeZone ?? null);
  let chartRefresh = $state(0);
  const display = $derived(settings ? popoverDisplay(settings.preferences) : { vendors: [], fable: false, tokens: false, calendar: false, pomodoro: false });
  const items = $derived(settings ? popoverItems(settings.preferences) : null);
  const vendors: string[] = $derived(display.vendors);
  let error = $state<string | null>(null);
  // 「N 分钟后重置」会随时间走，报告不变也要跟着变，所以「现在」是状态不是常量。
  let now = $state(new Date());

  let details = $state(false);

  const runtime = $derived(status?.runtime ?? null);
  const started = $derived(runtime?.started ?? false);
  const thresholds = $derived(runtime?.quotaThresholds ?? []);
  const sourceCapabilities = $derived(new Map((status?.sources ?? []).map(source => [source.vendor, source])));

  // 块的顺序跟 `status.runtime.agents`（注册表顺序），没探测到的不画；
  // 除三家主力外，任何具备额度能力的已检测来源也自动以标准额度卡片呈现。
  const cards = $derived(
    (runtime?.agents ?? [])
      .filter((agent) => {
        if (!agent.detected) return false;
        const isPrimary = ["codex", "claude", "antigravity"].includes(agent.vendor);
        const hasQuotaCard = (currentQuotas[agent.vendor]?.length ?? 0) > 0 || Boolean(sourceCapabilities.get(agent.vendor)?.hasQuota);
        if (!isPrimary && !hasQuotaCard) return false;
        const allowed = items ? isPopoverVendorVisible(agent.vendor, items) : vendors.includes(agent.vendor);
        return allowed || (agent.vendor === "claude" && display.fable);
      })
      .map((agent) => {
        const generalEnabled = items ? isPopoverVendorVisible(agent.vendor, items) : vendors.includes(agent.vendor);
        return {
          vendor: agent.vendor,
          displayName: agent.vendor === "claude" && !generalEnabled ? "Claude Fable" : agent.displayName,
          account: accountLabel(report?.accounts ?? [], agent.vendor),
          // 显示哪些窗口由 core 判定一次（当前账号的窗口），前端只按 vendor 取。
          quotas: popoverQuotas(currentQuotas[agent.vendor] ?? [], generalEnabled, display.fable),
          showTokens: display.tokens && generalEnabled,
          thresholds: ruleThresholds(settings?.preferences, report?.accounts ?? [], agent.vendor, thresholds),
          // 没有报告是「—」不是 0：与 core 摘要同一口径。
          tokens: report ? todayTokens(report.usage, agent.vendor, now, timeZone) : null,
          notice: report?.notices?.[agent.vendor] ?? null,
        };
      }),
  );
  const cardVendors = $derived(new Set(cards.map(card => card.vendor)));
  const healthy = $derived(cards.filter(card => {
    const checkQuotas = card.quotas.filter(quota => !isUsageShareWindow(quota));
    return checkQuotas.length > 0 && !card.notice && checkQuotas.every(quota => quotaLevel(quota.remainingPct, card.thresholds) === "ok" && !isStale(quota.observedAt, now, runtime?.staleAfterSeconds));
  }).length);
  // 不带额度接口的活动来源不进入额度卡片与健康比，开启 Token 用量且未隐藏时纳入汇总与历史柱图。
  const activityOnlyAgents = $derived.by(() => {
    const list = new Map<string, string>();
    const allowed = (vendor: string) => (items ? isPopoverVendorVisible(vendor, items) : true);
    for (const agent of runtime?.agents ?? []) {
      if (agent.detected && !["codex", "claude", "antigravity"].includes(agent.vendor) && !cardVendors.has(agent.vendor) && allowed(agent.vendor)) {
        list.set(agent.vendor, agent.displayName);
      }
    }
    for (const bucket of report?.usage ?? []) {
      if (!["codex", "claude", "antigravity"].includes(bucket.vendor) && !cardVendors.has(bucket.vendor) && !list.has(bucket.vendor) && allowed(bucket.vendor)) {
        list.set(bucket.vendor, vendorName(runtime?.agents, bucket.vendor));
      }
    }
    return [...list].map(([vendor, displayName]) => ({
      vendor,
      displayName,
      tokens: report ? todayTokens(report.usage, vendor, now, timeZone) : null,
    }));
  });
  const usageVendors = $derived([...new Set([...cards.map(card => card.vendor), ...vendors, ...activityOnlyAgents.map(agent => agent.vendor)])]);

  const visibleCards = $derived(cards.filter(card => quotaEnabled || card.showTokens));
  const hasListRows = $derived(visibleCards.length > 0 || (Boolean(settings && display.tokens) && activityOnlyAgents.length > 0));
  const showTokenColumn = $derived(Boolean(display.tokens) && (visibleCards.some(card => card.showTokens) || activityOnlyAgents.length > 0));

  function fail(what: string, cause: unknown): void {
    error = `${what}：${cause instanceof Error ? cause.message : String(cause)}`;
  }

  onMount(() => {
    const reports = initialSnapshot<DesktopReport | null>(next => { snapshot = next; now = new Date(); });
    const statuses = initialSnapshot<DesktopStatus>(next => { status = next; });
    const unlisten: UnlistenFn[] = [];
    // `listen` 是异步的：组件可能在某一个 resolve 之前就被卸载，那时清理函数
    // 早已跑过、`unlisten` 还是空的，于是那个订阅永远摘不掉——弹窗每开关一次
    // 就多攒一个，回调还会往已经没人看的状态里写。resolve 回来先问一句卸载没有。
    let disposed = false;
    const keep = (off: UnlistenFn): void => {
      if (disposed) {
        off();
      } else {
        unlisten.push(off);
      }
    };
    let settingsVersion = 0;
    const loadSettings = async () => {
      const version = ++settingsVersion;
      try {
        const next = await ipc.desktopSettings();
        if (!disposed && version === settingsVersion) settings = next;
      } catch (cause) { if (!disposed) fail("读取显示设置", cause); }
    };

    // 相对时间每半分钟重算一次；报告不动的时候也得走。
    const tick = setInterval(() => (now = new Date()), 30_000);

    void (async () => {
      try {
        keep(await ipc.onDesktopSettings((next) => { settingsVersion++; settings = next; }));
        keep(await ipc.onWindowFocus(() => { void loadSettings(); chartRefresh++; now = new Date(); }));
        keep(await ipc.onRefresh(() => { chartRefresh++; now = new Date(); }));
        keep(await ipc.onStatus(statuses.accept));
        keep(
          await ipc.onReport(reports.accept),
        );
      } catch (cause) {
        fail("订阅事件", cause);
      }

      await loadSettings();

      await Promise.all([
        statuses.load(ipc.status, cause => fail("取状态", cause)),
        reports.load(ipc.reportSnapshot),
      ]);
    })();

    return () => {
      disposed = true;
      reports.dispose();
      statuses.dispose();
      clearInterval(tick);
      for (const off of unlisten) {
        off();
      }
      unlisten.length = 0;
    };
  });

</script>

{#if error}<p class="error" role="alert">{error}</p>{/if}
    <CollapsibleSection id="token-usage" title={display.tokens ? "Token 用量" : "AI 额度"} badge={!quotaEnabled ? undefined : cards.length ? `${healthy}/${cards.length} 正常` : "等待读数"}>
    {#if !quotaEnabled}<p class="idle" role="status">{quotaFetchDisabledMessage}</p>{/if}
    {#if hasListRows}
      <div class="list-head" aria-hidden="true">
        <span>{quotaEnabled ? "来源与剩余额度" : "来源"}</span>
        {#if showTokenColumn}<span>今日 Token</span>{/if}
      </div>
    {/if}
    <div class="agents">
      {#each visibleCards as card (card.vendor)}
        <div class="agent-entry">
          <AgentCard vendor={card.vendor}
            displayName={card.displayName}
            account={card.account}
            quotas={quotaEnabled ? card.quotas : []}
            showQuotas={quotaEnabled}
            thresholds={card.thresholds}
            tokens={card.tokens}
            showTokens={card.showTokens}
            notice={quotaEnabled ? card.notice : null}
            {now}
            {timeZone}
            staleAfterSeconds={runtime?.staleAfterSeconds}
          />
        </div>
      {:else}
        {#if quotaEnabled && !(settings && display.tokens && activityOnlyAgents.length > 0)}
          <p class="idle">
            {!settings ? "正在读取显示设置…" : vendors.length === 0 && !display.fable ? "已隐藏所有 Agent，可在设置中重新启用" : started ? "尚未检测到已启用的 Agent" : "采集尚未启动"}
          </p>
        {/if}
      {/each}
    </div>
    {#if settings && display.tokens && activityOnlyAgents.length > 0}
      <div class="activity-tokens" class:has-prev={visibleCards.length > 0} aria-label="活动来源今日 Token">
        {#each activityOnlyAgents as agent (agent.vendor)}
          <div class="activity-row">
            <div class="activity-title">
              <span class="activity-dot" aria-hidden="true"></span>
              <span class="activity-name">{agent.displayName}</span>
            </div>
            <span class="activity-value">{agent.tokens === null ? "—" : formatThousands(agent.tokens)}</span>
          </div>
        {/each}
      </div>
    {/if}
    {#if settings && display.tokens}
      <div class="details" class:expanded={details}><button type="button" aria-expanded={details} aria-controls="usage-details" onclick={() => details = !details}>{details ? "收起详细用量数据" : "查看详细用量数据"}<span class="details-chevron" class:expanded={details}><Icon name="chevron" size={12}/></span></button></div>
      <div id="usage-details" hidden={!details}><PopoverUsage {context} vendors={usageVendors} {now} {timeZone} refreshKey={chartRefresh} ready={started} agents={runtime?.agents} /></div>
    {/if}
    </CollapsibleSection>

<style>
  .error { color: var(--danger); font-size: 12px; }
  .idle {
    margin: 0;
    padding: 18px 8px;
    font-size: 12.5px;
    color: var(--fg-dim);
    text-align: center;
  }
  .list-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-top: 8px;
    padding: 0 0 5px;
    border-bottom: 1px solid var(--popover-card-line, var(--line));
    font-size: 10px;
    font-weight: 600;
    color: var(--fg-dim);
  }
  .agents {
    display: flex;
    flex-direction: column;
  }
  .agent-entry + .agent-entry {
    border-top: 1px solid var(--popover-card-line, var(--line));
  }
  .activity-tokens {
    display: flex;
    flex-direction: column;
  }
  .activity-tokens.has-prev {
    border-top: 1px solid var(--popover-card-line, var(--line));
  }
  .activity-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 0;
    min-width: 0;
  }
  .activity-row + .activity-row {
    border-top: 1px solid var(--popover-card-line, var(--line));
  }
  .activity-title {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
  }
  .activity-dot {
    width: 7.5px;
    height: 7.5px;
    border-radius: 50%;
    background: #0ea5e9;
    flex: none;
  }
  .activity-name {
    font-size: 12.5px;
    font-weight: 700;
    letter-spacing: -0.15px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .activity-value {
    flex: none;
    font-size: 12.5px;
    font-weight: 700;
    color: var(--fg);
    font-variant-numeric: tabular-nums;
  }
  .details {
    display: flex;
    margin: 2px -13px -12px;
    border-top: 1px solid var(--popover-card-line, var(--line));
  }
  .details.expanded {
    margin-bottom: 0;
  }
  .details button {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 4px;
    padding: 8px 13px;
    border: 0;
    border-radius: 0 0 12px 12px;
    background: transparent;
    color: var(--fg-muted);
    font-size: 11px;
    font-weight: 600;
    transition: background 120ms ease, color 120ms ease;
  }
  .details.expanded button {
    border-radius: 0;
  }
  .details button:hover {
    background: var(--hover);
    color: var(--fg);
  }
  .details button:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: -2px;
  }
  .details-chevron {
    display: inline-flex;
    transition: transform 120ms ease;
  }
  .details-chevron.expanded {
    transform: rotate(90deg);
  }
  @media (prefers-reduced-motion: reduce) {
    .details button, .details-chevron {
      transition: none;
    }
  }
</style>
