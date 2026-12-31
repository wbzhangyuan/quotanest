<script lang="ts">
  import { untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";

  import type { AgentStatus } from "$protocol/AgentStatus";
  import { formatThousands, vendorName } from "../../../packages/plugin-ui/src/lib/view";
  import { axisTokenLabel, usagePeriods, usagePlan, type UsagePeriod } from "../../../packages/plugin-ui/src/lib/usage-history";

  const periodKey = "quotanest.popover.usage-period";
  function restorePeriod(): UsagePeriod {
    try {
      const saved = localStorage.getItem(periodKey);
      return usagePeriods.find(option => option.key === saved)?.key ?? "day";
    } catch {
      return "day";
    }
  }

  function selectPeriod(next: UsagePeriod) {
    period = next;
    try { localStorage.setItem(periodKey, next); }
    catch (cause) { console.warn("保存用量维度失败", cause); }
  }

  let { context, vendors, now, refreshKey, ready, agents, timeZone = null }: { context: PluginContext; vendors: string[]; now: Date; refreshKey: number; ready: boolean; timeZone?: string | null; agents?: readonly AgentStatus[] } = $props();
  const { usageHistogram } = createHostClient(untrack(() => context));
  let period = $state<UsagePeriod>(restorePeriod());
  let totals = $state<number[] | null>(null);
  let loading = $state(false);
  let error = $state("");
  let selected = $state<number | null>(null);
  let tooltipX = $state(0);
  let tooltipY = $state(0);
  let chartSvg = $state<SVGSVGElement | null>(null);
  let valueAxis = $state<SVGGElement | null>(null);
  let plotLeft = $state(48);
  let retry = $state(0);
  const plan = $derived(usagePlan(period, now, timeZone));
  const request = $derived(JSON.stringify({ boundaries: plan.boundaries, vendors }));
  const total = $derived(totals?.reduce((sum, value) => sum + value, 0) ?? 0);
  const peak = $derived(Math.max(1, ...(totals ?? [])));
  const count = $derived(plan.labels.length);
  const slot = $derived((334 - plotLeft) / count);
  const axisLabels = $derived([0, 0.5, 1].map(fraction => axisTokenLabel(Math.round(peak * fraction))));
  const ticks = $derived(count <= 12 ? Array.from({ length: count }, (_, i) => i)
    : [...new Set([0, Math.floor(count / 4), Math.floor(count / 2), Math.floor(count * 3 / 4), count - 1])]);

  function showPoint(event: PointerEvent, index: number) {
    if (totals === null || !chartSvg) return;
    const bounds = chartSvg.getBoundingClientRect();
    selected = index;
    tooltipX = Math.max(102, Math.min(bounds.width - 102, event.clientX - bounds.left));
    tooltipY = Math.max(0, Math.min(bounds.height - 34, event.clientY - bounds.top - 42));
  }

  function focusPoint(index: number) {
    if (totals === null || !chartSvg) return;
    selected = index;
    const width = chartSvg.getBoundingClientRect().width;
    tooltipX = Math.max(102, Math.min(width - 102, (plotLeft + (index + 0.5) * slot) / 340 * width));
    tooltipY = 0;
  }

  // 刻度宽度受数值和实际字体影响；隐藏图表展开后也需重新测量。
  $effect(() => {
    axisLabels;
    const group = valueAxis, svg = chartSvg;
    if (!group || !svg) return;
    let disposed = false;
    const measure = () => {
      if (disposed) return;
      const width = Math.max(0, ...Array.from(group.querySelectorAll("text"), text => text.getComputedTextLength()));
      plotLeft = Math.max(48, Math.ceil(width) + 12);
    };
    const observer = new ResizeObserver(measure);
    observer.observe(svg);
    measure();
    void document.fonts.ready.then(measure);
    return () => { disposed = true; observer.disconnect(); };
  });

  // 每次切换隔离自己的请求；晚到的旧结果不能覆盖当前维度或 Agent 选择。
  $effect(() => {
    const query = JSON.parse(request) as { boundaries: string[]; vendors: string[] };
    void refreshKey;
    void retry;
    const canLoad = ready && query.vendors.length > 0;
    let disposed = false;
    let inFlight = false;
    let revision: string | undefined;
    totals = null;
    selected = null;
    error = "";
    loading = canLoad;
    async function load() {
      if (inFlight || !canLoad) return;
      inFlight = true;
      loading = true;
      try {
        const next = await usageHistogram(query.boundaries, query.vendors, revision);
        if (!disposed) {
          revision = next.revision;
          if (next.kind === "changed") totals = next.totals;
          error = "";
        }
      } catch (cause) {
        if (!disposed) { revision = undefined; totals = null; error = String(cause); }
      } finally {
        inFlight = false;
        if (!disposed) loading = false;
      }
    }
    void load();
    const timer = setInterval(() => void load(), 30_000);
    return () => { disposed = true; clearInterval(timer); };
  });
</script>

<div class="usage-history">
    <div class="periods segmented-control" role="group" aria-label="用量统计维度">
      {#each usagePeriods as option}
        <button type="button" aria-pressed={period === option.key}
          disabled={loading && period === option.key}
          onclick={() => selectPeriod(option.key)}>{option.label}</button>
      {/each}
    </div>
  <div aria-busy={loading}>
  <div class="summary">
    <span>{plan.title}</span>
    <strong>{totals === null ? "—" : formatThousands(total)} <small>Token</small></strong>
  </div>
  {#if vendors.length === 0}
    <p class="state">在设置中启用 Codex 或 Claude Code 查看用量。</p>
  {:else if !ready}
    <p class="state">采集启动后读取历史用量。</p>
  {:else if error}
    <div class="state error" role="alert">
      <p>{error}</p><button disabled={loading} onclick={() => retry++}>重新读取用量</button>
    </div>
  {:else}
    <div class="chart">
    <svg bind:this={chartSvg} viewBox="0 0 340 148" aria-label={`${plan.title} Token 柱状图`} role="group">
      <g class="value-axis" bind:this={valueAxis}>
      {#each [0, 0.5, 1] as fraction, i}
        <line x1={plotLeft} x2="334" y1={122 - fraction * 105} y2={122 - fraction * 105} />
        <text x={plotLeft - 8} y={125 - fraction * 105} text-anchor="end">{axisLabels[i]}</text>
      {/each}
      </g>
      {#each plan.labels as label, i}
        {@const value = totals?.[i] ?? 0}
        {@const height = value / peak * 105}
        <g role="button" tabindex={totals === null ? -1 : 0}
          aria-label={`${plan.details[i]}：${totals === null ? "正在读取" : `${formatThousands(value)} Token`}`}
          onpointerenter={(event) => showPoint(event, i)} onpointermove={(event) => showPoint(event, i)}
          onpointerleave={() => selected = null} onfocus={() => focusPoint(i)} onblur={() => selected = null}
          onclick={() => focusPoint(i)}
          onkeydown={(event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); focusPoint(i); } }}>
          <rect class="hit" x={plotLeft + i * slot} y="14" width={slot} height="108" />
          <rect class="bar" class:selected={selected === i} x={plotLeft + i * slot + slot * 0.14}
            y={122 - height} width={slot * 0.72} {height} rx="1" />
        </g>
      {/each}
      {#each ticks as i}
        <text x={plotLeft + (i + 0.5) * slot} y="141" text-anchor="middle">{plan.labels[i]}</text>
      {/each}
      {#if totals !== null && total === 0}
        <text x="188" y="69" text-anchor="middle">此范围暂无用量记录</text>
      {/if}
    </svg>
    {#if selected !== null && totals !== null}
      <div class="chart-tooltip" role="tooltip" style:left={`${tooltipX}px`} style:top={`${tooltipY}px`}>
        {plan.details[selected]} · {formatThousands(totals[selected] ?? 0)} Token
      </div>
    {/if}
    </div>
  {/if}
  <p class="note">{vendors.map(v => vendorName(agents, v)).join(" + ") || "未选择 Agent"} · 仅统计本机已采集记录</p>
  </div>
</div>

<style>
  .summary { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .usage-history { margin-top: 12px; border-top: 1px solid var(--line); padding-top: 10px; }
  .periods { width: max-content; margin-left: auto; }
  .periods button { min-width: 27px; padding: 3px 6px; font-size: 12px; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .summary { margin-top: 10px; font-size: 11px; color: var(--fg-muted); }
  strong { color: var(--fg); font-size: 13px; }
  small { font-size: 10px; font-weight: 400; color: var(--fg-dim); }
  .chart { position: relative; }
  svg { display: block; width: 100%; height: auto; margin-top: 5px; }
  line { stroke: var(--line); stroke-width: 0.7; }
  svg text { fill: var(--fg-muted); font-size: 9px; font-family: inherit; }
  .hit { fill: transparent; }
  .bar { fill: var(--accent); opacity: 0.8; }
  .bar.selected { opacity: 1; }
  g:focus-visible { outline: 1px solid var(--accent); outline-offset: 1px; }
  .chart-tooltip { position: absolute; z-index: 2; transform: translateX(-50%); pointer-events: none; white-space: nowrap; padding: 5px 8px; border: 1px solid var(--rim); border-radius: 6px; background: var(--surface); color: var(--fg); box-shadow: 0 3px 10px #0002; font-size: 11px; font-variant-numeric: tabular-nums; }
  .note { margin: 4px 0 0; font-size: 10px; color: var(--fg-dim); min-height: 14px; }
  .state { min-height: 120px; display: flex; align-items: center; justify-content: center; font-size: 12px; color: var(--fg-muted); text-align: center; }
  .error { flex-direction: column; overflow-wrap: anywhere; color: var(--danger); }
  .error button { background: var(--action-bg); border: 1px solid var(--rim); border-radius: 6px; padding: 5px 10px; font-size: 12px; }
</style>
