<script lang="ts">
  import type { TokenBucket } from "$protocol/TokenBucket";
  import { dashboardTrend, trendLayout, sources, type UsageMetric } from "./lib/dashboard";
  import { tokenFields, tokenLabels } from "./lib/tokens";
  import { clockLabel, formatThousands } from "./lib/view";
  import { formatOverviewTokens } from "./lib/usage-history";
  import { dateKey } from "./lib/time-zone";
  let { buckets, start, end, metric = "total", timeZone = null, series = null, compactTokens = false }: { buckets: TokenBucket[]; start: number; end: number; metric?: UsageMetric; timeZone?: string | null; series?: { name: string; color: string } | null; compactTokens?: boolean } = $props();
  const bins = $derived(dashboardTrend(buckets, start, end, metric, timeZone));
  // 横轴只依据总用量压缩，切换统计维度不移动数据点。
  const activity = $derived(metric === "total" ? bins : dashboardTrend(buckets, start, end, "total", timeZone));
  const segments = $derived(trendLayout(activity));
  const compressed = $derived(segments.some(segment => segment.compressed));
  const peak = $derived(Math.max(1, ...bins.map(bin => bin.total)));
  const max = $derived(peak <= 2 ? 2 : Math.ceil(peak / 10 ** Math.floor(Math.log10(peak))) * 10 ** Math.floor(Math.log10(peak)));
  const label = (at: number) => end - start > 26 * 3600000 ? dateKey(new Date(at), timeZone).slice(5).replace("-", "/") : clockLabel(at, false, timeZone);
  const tokenLabel = $derived(compactTokens ? formatOverviewTokens : formatThousands);
  function tickLabel(value: number) {
    return !compactTokens && value >= 100000 ? `${Math.round(value / 10000)}万` : tokenLabel(Math.round(value));
  }
  const metricName = $derived(metric === "total" ? "总 Token" : tokenLabels[tokenFields.indexOf(metric)]);
  let chartWidth = $state(720);
  let chartHeight = $state(240);
  const plotLeft = 54;
  const plotTop = 22;
  const plotWidth = $derived(Math.max(1, chartWidth - plotLeft - 10));
  const baseline = $derived(chartHeight - 28);
  const plotHeight = $derived(Math.max(1, baseline - plotTop));
  const points = $derived(segments.map(segment => ({
    at: bins[segment.first].at,
    value: bins[segment.first].total,
    x: plotLeft + (segment.left + segment.right) / 2 * plotWidth,
    y: baseline - bins[segment.first].total * plotHeight / max,
  })));
  const linePath = $derived(points.map((point, index) => `${index ? "L" : "M"} ${point.x} ${point.y}`).join(" "));
  const ticks = $derived.by(() => {
    const values = [{ position: 0, at: start }, { position: 1, at: end - 1 }];
    // 优先显示整点，再填入足够远的桶标签；始终保留区间两端。
    const candidates = segments.filter(segment => !segment.compressed).map(segment => ({
      position: (segment.left + segment.right) / 2, at: bins[segment.first].at,
    })).sort((a, b) => Number(label(b.at)?.endsWith(":00")) - Number(label(a.at)?.endsWith(":00")) || a.at - b.at);
    for (const candidate of candidates) {
      if (values.every(tick => Math.abs(tick.position - candidate.position) * plotWidth >= 72)) values.push(candidate);
    }
    return values.sort((a, b) => a.position - b.position);
  });
  let hovered = $state<{ index: number; left: number } | null>(null);
  let focused = $state(false);
  const hoveredSegment = $derived(hovered ? segments[hovered.index] : null);
  const hoveredBin = $derived(hoveredSegment ? bins[hoveredSegment.first] : null);
  const selectedText = $derived.by(() => {
    if (!hoveredBin || !hoveredSegment) return "使用左右方向键查看时段，Home 和 End 跳至首尾";
    const range = `${label(hoveredBin.at)} 至 ${label((bins[hoveredSegment.last + 1]?.at ?? end) - 1)}`;
    const detail = series ? series.name : sources.flatMap((source, index) =>
      hoveredBin.values[index] > 0 ? [`${source.name} ${tokenLabel(hoveredBin.values[index])}`] : []).join("，");
    return [range, ...(hoveredSegment.compressed ? ["无用量时段"] : []), `${metricName} ${tokenLabel(hoveredBin.total)}`, detail].filter(Boolean).join("，");
  });
  $effect(() => { segments; metric; chartWidth; chartHeight; hovered = null; });

  function selectSegment(index: number) {
    if (!segments.length) return;
    index = Math.max(0, Math.min(segments.length - 1, index));
    const segment = segments[index];
    hovered = { index, left: Math.max(0, Math.min(chartWidth - 190, plotLeft + (segment.left + segment.right) / 2 * plotWidth + 12)) };
  }
  function navigate(event: KeyboardEvent) {
    let index = hovered?.index ?? 0;
    if (event.key === "ArrowRight" || event.key === "ArrowUp") index++;
    else if (event.key === "ArrowLeft" || event.key === "ArrowDown") index--;
    else if (event.key === "Home") index = 0;
    else if (event.key === "End") index = segments.length - 1;
    else return;
    event.preventDefault();
    selectSegment(index);
  }

  function showValue(event: PointerEvent) {
    const bounds = event.currentTarget instanceof SVGSVGElement ? event.currentTarget.getBoundingClientRect() : null;
    if (!bounds || !segments.length) return;
    const x = (event.clientX - bounds.left - plotLeft) / plotWidth;
    const y = event.clientY - bounds.top;
    if (x < 0 || x > 1 || y < plotTop || y > baseline) { hovered = null; return; }
    const index = x === 1 ? segments.length - 1 : segments.findIndex(segment => x >= segment.left && x < segment.right);
    hovered = index < 0 ? null : {
      index, left: Math.max(0, Math.min(bounds.width - 190, event.clientX - bounds.left + 12)),
    };
  }
</script>

<div class="chart" bind:clientWidth={chartWidth} bind:clientHeight={chartHeight}>
<svg viewBox={`0 0 ${chartWidth} ${chartHeight}`} role="slider" tabindex="0" aria-roledescription="可交互趋势图"
  aria-label={`用量趋势，${series ? `${series.name}折线图` : "按模型来源堆叠"}${compressed ? "；连续无用量时段已压缩" : ""}`}
  aria-valuemin={0} aria-valuemax={Math.max(0, segments.length - 1)} aria-valuenow={hovered?.index ?? 0} aria-valuetext={selectedText}
  onfocus={() => { focused = true; selectSegment(0); }} onblur={() => { focused = false; hovered = null; }} onkeydown={navigate}
  onpointerenter={showValue} onpointermove={showValue} onpointerleave={() => { if (!focused) hovered = null; }}>
  {#each segments.filter(segment => segment.compressed) as segment}
    <rect class="compressed-band" x={plotLeft + segment.left * plotWidth} y={plotTop} width={(segment.right - segment.left) * plotWidth} height={plotHeight}/>
    <path class="axis-break" d={`M ${plotLeft + (segment.left + segment.right) / 2 * plotWidth - 5} ${baseline + 3} l 4 -6 m 1 6 l 4 -6`}/>
  {/each}
  {#each [0, 0.5, 1] as fraction}
    {@const value = tickLabel(max * fraction)}
    <line x1={plotLeft} x2={plotLeft + plotWidth} y1={baseline - fraction * plotHeight} y2={baseline - fraction * plotHeight} class="grid" />
    {#if !compactTokens || fraction !== 0.5 || value !== tickLabel(max)}
      <text x={plotLeft - 8} y={baseline + 4 - fraction * plotHeight} text-anchor="end">{value}</text>
    {/if}
  {/each}
  {#if series}
    <path class="trend-line" d={linePath} stroke={series.color}/>
    {#each points as point}
      {#if point.value > 0}
        <circle data-bin-start={point.at} cx={point.x} cy={point.y} r="2.5" fill={series.color}/>
      {/if}
    {/each}
  {:else}
  {#each segments as segment}
    {#if !segment.compressed}
      {@const bin = bins[segment.first]}
      {@const width = Math.min(32, (segment.right - segment.left) * plotWidth * 0.62)}
      <g data-bin-start={bin.at}>
        {#each sources as source, index}
          <rect x={plotLeft + (segment.left + segment.right) / 2 * plotWidth - width / 2} y={baseline - bin.values.slice(0, index + 1).reduce((sum, value) => sum + value, 0) * plotHeight / max} {width} height={bin.values[index] * plotHeight / max} fill={source.color} rx="1.5" />
        {/each}
      </g>
    {/if}
  {/each}
  {/if}
  {#each ticks as tick}
    <text x={plotLeft + tick.position * plotWidth} y={chartHeight - 6} text-anchor={tick.position === 0 ? "start" : tick.position === 1 ? "end" : "middle"}>{label(tick.at)}</text>
  {/each}
  {#if compressed}<text class="compression-note" x={plotLeft + plotWidth} y="11" text-anchor="end">// 无用量时段已压缩</text>{/if}
  {#if !bins.some(bin => bin.total > 0)}<text x={plotLeft + plotWidth / 2} y={plotTop + plotHeight / 2} text-anchor="middle">该时间范围暂无已入账用量</text>{/if}
  {#if focused && hoveredSegment}<line class="selection-line" x1={plotLeft + (hoveredSegment.left + hoveredSegment.right) / 2 * plotWidth} x2={plotLeft + (hoveredSegment.left + hoveredSegment.right) / 2 * plotWidth} y1={plotTop} y2={baseline} />{/if}
</svg>
{#if hovered && hoveredBin && hoveredSegment}
  <div class="tooltip" role="tooltip" style:left={`${hovered.left}px`}>
    <strong>{label(hoveredBin.at)} – {label((bins[hoveredSegment.last + 1]?.at ?? end) - 1)}</strong>
    {#if hoveredSegment.compressed}<div class="gap-note">无用量时段 · 已压缩</div>{/if}
    {#if series}
      <div class="tooltip-row"><span><i style:background={series.color}></i>{series.name}</span><b>{tokenLabel(hoveredBin.total)}</b></div>
    {:else}
    {#each sources as source, index}
      {#if hoveredBin.values[index] > 0}<div class="tooltip-row"><span><i style:background={source.color}></i>{source.name}</span><b>{tokenLabel(hoveredBin.values[index])}</b></div>{/if}
    {/each}
    {/if}
    <div class="tooltip-row total"><span>{metricName}</span><b>{tokenLabel(hoveredBin.total)}</b></div>
  </div>
{/if}
</div>
<style>
  .chart { position: relative; flex: 1; min-height: var(--usage-trend-min-height, 144px); min-width: 0; }
  svg { position: absolute; inset: 0; width: 100%; height: 100%; display: block; overflow: visible; }
  svg:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }
  .selection-line { stroke: var(--accent); stroke-width: 1; stroke-dasharray: 3 3; pointer-events: none; }
  text { fill: var(--fg-muted); font-size: 10px; font-family: inherit; }
  .grid { stroke: var(--line); stroke-width: 0.7; }
  .trend-line { fill: none; stroke-width: 2; stroke-linecap: round; stroke-linejoin: round; }
  .compressed-band { fill: var(--dash-metric-gray); opacity: .65; }
  .axis-break { fill: none; stroke: var(--fg-muted); stroke-width: 1.2; }
  .compression-note { font-size: 9px; }
  g:hover { opacity: 0.72; }
  .tooltip { position: absolute; top: 16px; z-index: 1; box-sizing: border-box; width: 190px; padding: 8px 10px; border: 1px solid var(--line); border-radius: 6px; background: var(--dash-panel); color: var(--fg); box-shadow: 0 5px 18px #0002; font-size: 11px; pointer-events: none; }
  .tooltip strong { display: block; margin-bottom: 5px; }
  .gap-note { color: var(--fg-muted); margin-bottom: 5px; }
  .tooltip-row { display: flex; justify-content: space-between; align-items: center; gap: 8px; padding: 2px 0; font-variant-numeric: tabular-nums; }
  .tooltip-row span { display: inline-flex; align-items: center; gap: 5px; }
  .tooltip-row i { width: 8px; height: 8px; border-radius: 2px; }
  .tooltip-row b { font-weight: 600; }
  .tooltip-row.total { margin-top: 4px; padding-top: 6px; border-top: 1px solid var(--line); }
</style>
