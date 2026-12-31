<script lang="ts">
  import type { QuotaWindow } from "$protocol/QuotaWindow";
  import SourceLogo from "./SourceLogo.svelte";
  import {
    GOOGLE_AI_ULTRA_POOL_NOTE,
    formatPctOneDecimal,
    formatThousands,
    isStale,
    isUsageShareWindow,
    pctInt,
    pctOneDecimal,
    quotaLevel,
    resetDetailLabel,
    resetLabel,
    sortUsageShareWindows,
    updatedLabel,
    usageSharePercent,
  } from "./lib/view";

  let { vendor, name, account, quotas, thresholds, tokens, notice, now, staleAfterSeconds, timeZone = null, compact = false }: {
    vendor: string; name: string; account: string | null; quotas: QuotaWindow[];
    // tokens 为 null 表示还没有报告，显示「—」；staleAfterSeconds 来自 status.runtime。
    thresholds: number[]; tokens: number | null; notice?: string; now: Date; timeZone?: string | null; staleAfterSeconds?: number; compact?: boolean;
  } = $props();
  const regularQuotas = $derived(quotas.filter((q) => !isUsageShareWindow(q)));
  const usageShareQuotas = $derived(sortUsageShareWindows(quotas.filter(isUsageShareWindow)));
  const observed = $derived(regularQuotas.map(q => q.observedAt).sort().at(-1));
  const stale = $derived(regularQuotas.some((quota) => isStale(quota.observedAt, now, staleAfterSeconds)));
</script>

<article class="quota-card" class:compact class:claude={vendor === "claude"} class:antigravity={vendor === "antigravity"} class:google-ai-ultra={vendor === "google-ai-ultra"} aria-label={`${name}${account ? ` · ${account}` : ""}额度`}>
  <div class="quota-content"><header>
    {#if compact}<SourceLogo {vendor} />{:else}<span class="vendor-icon {vendor}" aria-hidden="true">{vendor === "claude" ? "✳" : "</>"}</span>{/if}
    <h3>{name}</h3>
    {#if account}<span class="account" title={account}>{account}</span>{/if}
    {#if !compact || stale}<small>{#if !compact}当前额度 · {updatedLabel(observed, false, timeZone)}{/if}{#if stale}<em class="stale" role="status">{compact ? "" : " · "}读数待更新</em>{/if}</small>{/if}
  </header>
  <div class="quota-rows">
    {#each regularQuotas as quota (quota.id)}
      {@const isUltraMonthly = quota.vendor === "google-ai-ultra" && !quota.modelFamily}
      {@const displayLabel = isUltraMonthly ? "月度额度" : quota.label}
      {@const level = quotaLevel(quota.remainingPct, thresholds)}
      {@const pct = isUltraMonthly ? pctOneDecimal(quota.remainingPct) : pctInt(quota.remainingPct)}
      {@const pctText = isUltraMonthly ? formatPctOneDecimal(quota.remainingPct) : `${pct}`}
      {@const usedText = formatPctOneDecimal(usageSharePercent(quota.remainingPct))}
      {@const resetText = isUltraMonthly ? resetDetailLabel(quota.resetAt, now, timeZone) : resetLabel(quota.resetAt, now, timeZone)}
      <div class="quota-row {level}">
        <strong class="label">{displayLabel}</strong>
        <span class="remaining">{isUltraMonthly ? `剩余 ${pctText}% · 已用 ${usedText}%` : `剩余 ${pctText}%`}</span>
        <div class="track" role="progressbar" aria-label={`${name} ${displayLabel}`} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-valuetext={`剩余 ${pctText}%${isUltraMonthly ? `，已用 ${usedText}%` : ""}${level === "low" ? "，额度偏低" : level === "empty" ? "，已用尽" : ""}`}>
          <div style:width={`${pct}%`}></div>
        </div>
        <span class="reset">{#if level !== "ok"}<em>{level === "empty" ? "已用尽" : "额度偏低"}</em>{/if}{resetText}</span>
      </div>
    {:else}
      <p class="empty">暂未获取到额度窗口</p>
    {/each}
    {#if usageShareQuotas.length > 0}
      <div class="usage-shares" aria-label="已用构成（降序占比）">
        <div class="share-head">已用构成（降序占比）</div>
        {#each usageShareQuotas as share (share.id)}
          {@const usedPct = usageSharePercent(share.remainingPct)}
          {@const usedText = formatPctOneDecimal(usedPct)}
          <div class="share-row">
            <span class="share-label" title={share.label}>{share.label}</span>
            <div class="share-track" aria-hidden="true"><div style:width={`${usedPct}%`}></div></div>
            <span class="share-pct">已用占比 {usedText}%</span>
          </div>
        {/each}
      </div>
    {/if}
    {#if vendor === "google-ai-ultra"}
      <p class="pool-note">{GOOGLE_AI_ULTRA_POOL_NOTE}</p>
    {/if}
  </div>
  {#if notice}<p class="notice">{notice}</p>{/if}
  {#if !compact}<footer><span>今日 Token</span><strong>{tokens === null ? "—" : formatThousands(tokens)}</strong></footer>{/if}</div>
</article>

<style>
  .quota-card { container: quota-card / inline-size; border: 1px solid var(--line); border-radius: 7px; min-width: 0; background: var(--dash-panel); }
  .quota-content { display: flex; flex-direction: column; height: 100%; padding: 12px 13px; }
  header { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 9px; min-width: 0; }
  h3 { margin: 0; font-size: 15px; white-space: nowrap; }
  .vendor-icon { display: grid; place-items: center; width: 29px; height: 29px; font-size: 12px; font-weight: 750; border-radius: 5px; color: #f4f7fa; background: #131b25; flex: none; }
  .vendor-icon.claude { color: #ee5630; background: transparent; font-size: 33px; font-weight: 400; }
  .account { border: 1px solid var(--line); border-radius: 5px; padding: 2px 6px; font-size: 10px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; max-width: 100%; }
  small { width: 100%; color: var(--fg-muted); font-size: 10px; }
  .quota-rows { margin: 8px 0; }
  .quota-row { display: grid; grid-template-columns: 55px 72px minmax(35px, 1fr) auto; align-items: center; gap: 8px; margin: 12px 0; }
  .label { font-size: 13px; overflow-wrap: anywhere; }
  .remaining { font-weight: 650; color: var(--dash-primary); font-size: 12px; white-space: nowrap; }
  .track { height: 6px; background: var(--track); border-radius: 8px; overflow: hidden; }
  .track div { height: 100%; background: var(--dash-primary); border-radius: inherit; }
  .reset { color: var(--fg-muted); font-size: 11px; text-align: right; }
  em { display: block; font-size: 10px; font-style: normal; color: var(--warn); }
  .low .remaining, .low em { color: var(--dash-orange); }
  .low .track div { background: var(--dash-orange); }
  .empty .remaining, .empty em { color: var(--danger); }
  .empty .track div { background: var(--danger); }
  footer { display: flex; align-items: center; justify-content: space-between; gap: 10px; border-top: 1px solid var(--line); padding-top: 10px; margin-top: auto; font-size: 11px; color: var(--fg-muted); }
  footer strong { font-size: 17px; color: var(--fg); }
  p.empty, .notice { color: var(--fg-muted); font-size: 12px; line-height: 1.6; overflow-wrap: anywhere; }
  @container quota-card (max-width: 480px) {
    .quota-row { grid-template-columns: minmax(65px, 1fr) 73px auto; gap: 7px 8px; margin: 10px 0; }
    .label { font-size: 12px; }
    .track { grid-column: 1 / -1; grid-row: 2; }
    .reset { grid-column: 3; grid-row: 1; font-size: 10px; }
  }
  small .stale { display: inline; font-size: inherit; color: var(--warn); }
  .compact { border: 0; border-radius: 0; background: transparent; }
  .compact .quota-content { padding: 10px 0; }
  .compact h3 { font-size: 13px; }
  .compact .account { border: 0; padding: 0; margin-left: auto; max-width: 60%; color: var(--fg-muted); }
  .compact .quota-rows { margin: 0 0 0 30px; }
  .compact .quota-row { grid-template-columns: minmax(55px, 1fr) auto minmax(80px, 1fr); gap: 6px 10px; margin: 8px 0 0; }
  .compact .track { grid-column: 1 / -1; grid-row: 2; height: 7px; }
  .compact .reset { grid-column: 3; grid-row: 1; font-size: 10px; }
  .compact .label { font-size: 11px; font-weight: 500; color: var(--fg-muted); }
  .compact .remaining { font-size: 11px; }
  .compact .notice, .compact p.empty { font-size: 11px; margin: 6px 0 0 30px; }
  .compact .quota-row.ok .track div { background: var(--dash-blue); }
  .compact.claude .quota-row.ok .track div { background: var(--dash-claude); }
  .compact.antigravity .quota-row.ok .track div { background: #0ea5e9; }
  .compact.google-ai-ultra .quota-row.ok .track div { background: #7c3aed; }
  .usage-shares { margin-top: 8px; padding-top: 6px; border-top: 1px dashed var(--line); display: flex; flex-direction: column; gap: 4px; }
  .share-head { font-size: 10.5px; color: var(--fg-muted); font-weight: 500; }
  .share-row { display: grid; grid-template-columns: minmax(90px, auto) minmax(48px, 1fr) auto; align-items: center; gap: 8px; }
  .share-label { font-size: 11px; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .share-track { height: 4px; background: var(--track); border-radius: 999px; overflow: hidden; }
  .share-track div { height: 100%; background: #a78bfa; border-radius: inherit; }
  .share-pct { font-size: 10.5px; color: var(--fg-muted); white-space: nowrap; }
  .pool-note { margin: 6px 0 0; font-size: 10.5px; line-height: 1.5; color: var(--fg-muted); }
</style>
