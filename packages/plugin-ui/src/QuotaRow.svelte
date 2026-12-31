<script lang="ts">
  // 单个额度窗口：统一采用四列紧凑列表行（主窗口 list 与专项模型 micro 共享同一对齐栅格）。
  // 着色档位与文案全由 `lib/view.ts` 的纯函数计算，组件只负责渲染。
  import type { QuotaWindow } from "$protocol/QuotaWindow";

  import {
    formatPctOneDecimal,
    pctInt,
    pctOneDecimal,
    quotaHint,
    quotaLevel,
    resetDetailLabel,
    resetLabel,
    usageSharePercent,
  } from "./lib/view";

  let {
    quota,
    thresholds,
    now,
    timeZone = null,
    variant = "list",
  }: {
    quota: QuotaWindow;
    thresholds: number[];
    now: Date;
    timeZone?: string | null;
    variant?: "list" | "micro";
  } = $props();

  const isUltraMonthly = $derived(quota.vendor === "google-ai-ultra" && !quota.modelFamily);
  const displayLabel = $derived(isUltraMonthly ? "月度额度" : quota.label);
  const pct = $derived(isUltraMonthly ? pctOneDecimal(quota.remainingPct) : pctInt(quota.remainingPct));
  const pctText = $derived(isUltraMonthly ? formatPctOneDecimal(quota.remainingPct) : `${pct}`);
  const usedText = $derived(formatPctOneDecimal(usageSharePercent(quota.remainingPct)));
  const level = $derived(quotaLevel(quota.remainingPct, thresholds));
  const hint = $derived(quotaHint(level, resetLabel(quota.resetAt, now, timeZone)));
  const hintTitle = $derived(isUltraMonthly ? resetDetailLabel(quota.resetAt, now, timeZone) : hint);
  const softFull = $derived(variant === "micro" && level === "ok" && pct >= 100);
</script>

<div class="quota-row" class:micro={variant === "micro"}>
  <span class="label" title={displayLabel}>{displayLabel}</span>
  <div class="track" role="progressbar" aria-label={displayLabel} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-valuetext={isUltraMonthly ? `剩余 ${pctText}%，已用 ${usedText}%` : `剩余 ${pctText}%`}>
    <div class="fill {level}" class:soft={softFull} style:transform={`scaleX(${pct / 100})`}></div>
  </div>
  <span class="pct {level}" title={isUltraMonthly ? `剩余 ${pctText}% · 已用 ${usedText}%` : undefined}><span class="sr-only">剩余 </span>{pctText}%</span>
  <span class="hint {level}" title={hintTitle}>{hint}</span>
</div>

<style>
  .quota-row {
    display: grid;
    grid-template-columns: 136px minmax(56px, 1fr) 36px minmax(78px, auto);
    align-items: center;
    gap: 8px;
    padding: 2.5px 0;
  }
  .quota-row.micro {
    padding: 2px 0;
  }
  .label {
    font-size: 11.5px;
    font-weight: 500;
    color: var(--fg-muted);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .quota-row.micro .label {
    font-size: 10.5px;
    color: var(--fg-dim);
  }
  .track {
    height: 4.5px;
    border-radius: 999px;
    background: var(--track);
    overflow: hidden;
  }
  .quota-row.micro .track {
    height: 4px;
  }
  .fill {
    height: 100%;
    border-radius: inherit;
    background: var(--agent-accent, var(--accent));
    transform-origin: left;
    transition: transform 0.2s ease-out;
  }
  .fill.soft {
    background: var(--agent-accent-soft, var(--agent-accent, var(--accent)));
  }
  .fill.low {
    background: var(--warn);
  }
  .fill.empty {
    background: var(--danger);
  }
  .pct {
    font-size: 11.5px;
    font-weight: 700;
    color: var(--fg);
    text-align: right;
    white-space: nowrap;
  }
  .quota-row.micro .pct {
    font-size: 10.5px;
    color: var(--agent-accent-fg, var(--agent-accent, var(--accent)));
  }
  .pct.low, .quota-row.micro .pct.low { color: var(--warn); }
  .pct.empty, .quota-row.micro .pct.empty { color: var(--danger); }
  .hint {
    font-size: 10px;
    color: var(--fg-dim);
    text-align: right;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hint.low { color: var(--warn); }
  .hint.empty { color: var(--danger); }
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
  @media (max-width: 400px) {
    .quota-row {
      grid-template-columns: 104px minmax(48px, 1fr) 34px minmax(68px, auto);
      gap: 7px;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .fill {
      transition: none;
    }
  }
</style>
