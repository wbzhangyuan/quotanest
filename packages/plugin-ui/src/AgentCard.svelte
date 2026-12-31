<script lang="ts">
  // 方案 B 列表项：去掉多层嵌套子卡，顶行单行展示来源、账号与今日 token；
  // 主额度统一纵向四列进度行，专项模型额度默认折叠为单行状态提示，点击即可展开核对。
  import type { QuotaWindow } from "$protocol/QuotaWindow";

  import QuotaRow from "./QuotaRow.svelte";
  import {
    GOOGLE_AI_ULTRA_POOL_NOTE,
    formatPctOneDecimal,
    formatThousands,
    isStale,
    isUsageShareWindow,
    pctInt,
    quotaLevel,
    sortUsageShareWindows,
    usageSharePercent,
  } from "./lib/view";

  let {
    displayName,
    vendor = "codex",
    account,
    quotas,
    thresholds,
    tokens,
    showTokens = true,
    showQuotas = true,
    notice,
    now,
    timeZone = null,
    staleAfterSeconds,
  }: {
    displayName: string;
    vendor?: string;
    account: string | null;
    quotas: QuotaWindow[];
    thresholds: number[];
    /** 今日 token；没有报告时为 null，显示「—」而不是 0。 */
    tokens: number | null;
    showTokens?: boolean;
    showQuotas?: boolean;
    notice: string | null;
    now: Date;
    timeZone?: string | null;
    /** 来自 status.runtime，前端不写常量；还没拿到状态时不判过期。 */
    staleAfterSeconds?: number;
  } = $props();

  let poolsExpanded = $state(false);

  // 任一窗口距上次采集超过阈值即标记；notice 另有一行灰字，不重复。
  const regularQuotas = $derived(quotas.filter((quota) => !isUsageShareWindow(quota)));
  const usageShareQuotas = $derived(sortUsageShareWindows(quotas.filter(isUsageShareWindow)));
  const stale = $derived(regularQuotas.some((quota) => isStale(quota.observedAt, now, staleAfterSeconds)));
  const hasGeneral = $derived(regularQuotas.some((quota) => !quota.modelFamily));
  const primaryQuotas = $derived(hasGeneral ? regularQuotas.filter((quota) => !quota.modelFamily) : regularQuotas);
  const poolQuotas = $derived(hasGeneral ? regularQuotas.filter((quota) => Boolean(quota.modelFamily)) : []);
  const emptyPoolCount = $derived(poolQuotas.filter((quota) => quotaLevel(quota.remainingPct, thresholds) === "empty").length);
  const lowPoolCount = $derived(poolQuotas.filter((quota) => quotaLevel(quota.remainingPct, thresholds) === "low").length);
  const fullPoolCount = $derived(poolQuotas.filter((quota) => pctInt(quota.remainingPct) >= 100).length);
  const poolSummary = $derived.by(() => {
    if (emptyPoolCount > 0 && lowPoolCount > 0) {
      return { text: `${emptyPoolCount} 项已用尽 · ${lowPoolCount} 项偏低`, tone: "empty" as const };
    }
    if (emptyPoolCount > 0) {
      return { text: `${emptyPoolCount} 项已用尽`, tone: "empty" as const };
    }
    if (lowPoolCount > 0) {
      return { text: `${lowPoolCount} 项偏低`, tone: "low" as const };
    }
    if (fullPoolCount === poolQuotas.length) {
      return { text: `${poolQuotas.length} 项 100%`, tone: "ok" as const };
    }
    return { text: `${poolQuotas.length} 项分组`, tone: "muted" as const };
  });
  const poolListId = $derived(`sub-pools-${vendor}`);
  const accentStyle = $derived(
    vendor === "claude"
      ? "--agent-accent: var(--token-output); --agent-accent-fg: var(--token-output); --agent-accent-soft: var(--token-output);"
      : vendor === "antigravity"
        ? "--agent-accent: #0ea5e9; --agent-accent-fg: var(--popover-ag-fg, #0284c7); --agent-accent-soft: var(--popover-ag-bar-soft, #67c5f7);"
        : vendor === "gemini-app"
          ? "--agent-accent: #4285f4; --agent-accent-fg: #2563eb; --agent-accent-soft: #93c5fd;"
          : vendor === "google-ai-ultra"
            ? "--agent-accent: #7c3aed; --agent-accent-fg: #6d28d9; --agent-accent-soft: #a78bfa;"
            : "--agent-accent: var(--accent); --agent-accent-fg: var(--accent); --agent-accent-soft: var(--accent);",
  );
</script>

<section class="agent-item" style={accentStyle}>
  <div class="agent-top">
    <div class="identity">
      <span class="agent-dot" aria-hidden="true"></span>
      <span class="name">{displayName}</span>
      {#if stale}
        <span class="stale" role="status">读数待更新</span>
      {/if}
      {#if account}
        <span class="account" title={account}>{account}</span>
      {/if}
    </div>
    {#if showTokens}
      <div class="tokens">
        <span class="sr-only">今日 token </span>
        <span class="value">{tokens === null ? "—" : formatThousands(tokens)}</span>
      </div>
    {/if}
  </div>

  {#if showQuotas && regularQuotas.length === 0}
    <p class="empty">暂无额度读数</p>
  {:else if showQuotas}
    <div class="quota-list">
      {#each primaryQuotas as quota (quota.id)}
        <QuotaRow {quota} {thresholds} {now} {timeZone} variant="list" />
      {/each}
    </div>
  {/if}

  {#if showQuotas && usageShareQuotas.length > 0}
    <div class="usage-shares" aria-label="已用构成（降序占比）">
      <div class="share-head">已用构成（降序占比）</div>
      {#each usageShareQuotas as share (share.id)}
        {@const usedPct = usageSharePercent(share.remainingPct)}
        {@const usedText = formatPctOneDecimal(usedPct)}
        <div class="share-row">
          <span class="share-label" title={share.label}>{share.label}</span>
          <div class="share-track" aria-hidden="true">
            <div class="share-fill" style:transform={`scaleX(${usedPct / 100})`}></div>
          </div>
          <span class="share-pct" title={`占当前已用月度额度的 ${usedText}%`}><span class="sr-only">已用占比 </span>{usedText}%</span>
        </div>
      {/each}
    </div>
  {/if}

  {#if showQuotas && vendor === "google-ai-ultra"}
    <p class="pool-note">{GOOGLE_AI_ULTRA_POOL_NOTE}</p>
  {/if}

  {#if showQuotas && poolQuotas.length > 0}
    <div class="sub-pools">
      <button
        type="button"
        class="sub-toggle"
        aria-expanded={poolsExpanded}
        aria-controls={poolListId}
        onclick={() => (poolsExpanded = !poolsExpanded)}
      >
        <span class="sub-title">专项模型额度（{poolQuotas.length}）</span>
        <span class="sub-summary {poolSummary.tone}">
          {poolSummary.text}
          <span class="sub-arrow" class:expanded={poolsExpanded} aria-hidden="true">▾</span>
        </span>
      </button>
      <div id={poolListId} class="sub-list" hidden={!poolsExpanded}>
        {#each poolQuotas as quota (quota.id)}
          <QuotaRow {quota} {thresholds} {now} {timeZone} variant="micro" />
        {/each}
      </div>
    </div>
  {/if}

  {#if notice}
    <p class="notice">{notice}</p>
  {/if}
</section>

<style>
  .agent-item {
    min-width: 0;
    padding: 8.5px 0;
  }
  .agent-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin-bottom: 5px;
  }
  .identity {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1;
  }
  .name {
    flex: none;
    font-size: 12.5px;
    font-weight: 700;
    letter-spacing: -0.15px;
    color: var(--fg);
    white-space: nowrap;
  }
  .account {
    min-width: 0;
    font-size: 10.5px;
    color: var(--fg-dim);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tokens {
    flex: none;
    text-align: right;
    line-height: 1.2;
  }
  .value {
    font-size: 12.5px;
    font-weight: 700;
    color: var(--fg);
    white-space: nowrap;
  }
  .quota-list {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sub-pools {
    margin-top: 4px;
  }
  .sub-toggle {
    width: 100%;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 3px 0 1px;
    border: 0;
    border-radius: 5px;
    background: transparent;
    color: var(--fg-dim);
    font-size: 10.5px;
    text-align: left;
  }
  .sub-toggle:hover {
    color: var(--fg-muted);
  }
  .sub-toggle:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .sub-title {
    font-weight: 500;
    white-space: nowrap;
  }
  .sub-summary {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-weight: 600;
    white-space: nowrap;
  }
  .sub-summary.ok { color: var(--agent-accent-fg, var(--accent)); }
  .sub-summary.low { color: var(--warn); }
  .sub-summary.empty { color: var(--danger); }
  .sub-summary.muted { color: var(--fg-muted); }
  .sub-arrow {
    display: inline-block;
    font-size: 10px;
    transition: transform 120ms ease;
  }
  .sub-arrow.expanded {
    transform: rotate(180deg);
  }
  .sub-list {
    margin-top: 4px;
    padding-top: 4px;
    border-top: 1px solid var(--popover-card-line, var(--line));
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .sub-list[hidden] {
    display: none;
  }
  .empty, .notice {
    margin: 4px 0 0;
    font-size: 10.5px;
    color: var(--fg-dim);
    overflow-wrap: anywhere;
  }
  .usage-shares {
    margin-top: 5px;
    padding-top: 4px;
    border-top: 1px dashed var(--popover-card-line, var(--line));
    display: flex;
    flex-direction: column;
    gap: 2.5px;
  }
  .share-head {
    font-size: 10px;
    font-weight: 500;
    color: var(--fg-dim);
  }
  .share-row {
    display: grid;
    grid-template-columns: 136px minmax(56px, 1fr) 44px;
    align-items: center;
    gap: 8px;
  }
  .share-label {
    font-size: 10.5px;
    color: var(--fg-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .share-track {
    height: 3.5px;
    border-radius: 999px;
    background: var(--track);
    overflow: hidden;
  }
  .share-fill {
    height: 100%;
    border-radius: inherit;
    background: var(--agent-accent-soft, var(--agent-accent, var(--accent)));
    transform-origin: left;
  }
  .share-pct {
    font-size: 10.5px;
    font-weight: 600;
    color: var(--fg-muted);
    text-align: right;
    white-space: nowrap;
  }
  .pool-note {
    margin: 4px 0 0;
    font-size: 10px;
    line-height: 1.45;
    color: var(--fg-dim);
  }
  .stale {
    flex: none;
    font-size: 10px;
    color: var(--warn);
    white-space: nowrap;
  }
  .agent-dot {
    width: 7.5px;
    height: 7.5px;
    border-radius: 50%;
    background: var(--agent-accent);
    flex: none;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    padding: 0;
    margin: -1px;
    overflow: hidden;
    clip: rect(0, 0, 0, 0);
    white-space: nowrap;
    border: 0;
  }
  @media (prefers-reduced-motion: reduce) {
    .sub-arrow {
      transition: none;
    }
  }
</style>
