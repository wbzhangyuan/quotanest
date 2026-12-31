<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { createPomodoroFeed } from "./lib/pomodoro-feed";
  import { pomodoroReport, durationLabel, type PomodoroRange } from "./lib/pomodoro-report";
  import { countdownLabel } from "./lib/pomodoro";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  let { context, timeZone }: { context: PluginContext; timeZone: string | null } = $props();
  const feed = createPomodoroFeed(untrack(() => context), true);
  let range = $state<PomodoroRange>("week");
  let now = $state(Date.now());
  let selected = $state<number | null>(null);
  let retrying = $state(false);
  async function retry() { retrying = true; try { await feed.refresh(); } finally { retrying = false; } }
  const data = $derived($feed.snapshot ? pomodoroReport($feed.snapshot, range, now, timeZone) : null);
  const maxMinutes = $derived(Math.max(1, ...data?.buckets.map(b => (b.focus + b.rest) / 60_000) ?? []));
  const top = $derived(maxMinutes > 5 ? Math.ceil(maxMinutes / 5) * 5 : Math.ceil(maxMinutes));
  const active = $derived($feed.snapshot?.active);
  const current = $derived(active ? `${active.phase === "focus" ? "专注" : "休息"}中 · ${countdownLabel(Math.max(0, Math.ceil(Math.min($feed.snapshot?.remainingMs ?? 0, active.deadline - now) / 1000)))}` : $feed.snapshot?.completed ? "本次已完成" : "计时未运行");
  $effect(() => { $feed.snapshot; now = Date.now(); });
  const detail = $derived(selected !== null ? data?.buckets[selected] : null);
  onMount(() => { const timer = setInterval(() => now = Date.now(), 1000); return () => clearInterval(timer); });
</script>

<section class="pomodoro-report" aria-labelledby="pomodoro-report-heading" aria-busy={$feed.loading}>
  <div class="heading"><div><h2 id="pomodoro-report-heading">番茄钟用时</h2><p>本机专注与休息 · 按应用时区统计</p></div>
    <div class="ranges segmented-control" role="group" aria-label="番茄钟统计范围">{#each [{id:"day",label:"今天"},{id:"week",label:"7 天"},{id:"month",label:"30 天"}] as item}<button type="button" aria-pressed={range === item.id} onclick={() => { range = item.id as PomodoroRange; selected = null; }}>{item.label}</button>{/each}</div>
  </div>
  {#if $feed.error}<p class="error" role="alert">{$feed.error}<button disabled={retrying} aria-busy={retrying} onclick={() => void retry()}>{retrying ? "正在读取…" : "重新读取"}</button></p>{/if}
  {#if data}
    <div class="totals"><div><span>专注时间</span><strong>{durationLabel(data.focus)}</strong></div><div><span>休息时间</span><strong>{durationLabel(data.rest)}</strong></div><div><span>完成番茄</span><strong>{data.completed}<small> 次</small></strong></div></div>
    <div class="chart-layout"><div class="axis" aria-hidden="true"><span>{top} 分</span><span>{top / 2} 分</span><span>0</span></div><div class="plot">
      <div class="grid" aria-hidden="true"><i></i><i></i><i></i></div>
      <div class="bars" role="group" aria-label="番茄钟用时趋势">{#each data.buckets as bucket,i}<div class="column"><button class="bar" type="button" aria-label={`${bucket.detail}：专注 ${durationLabel(bucket.focus)}，休息 ${durationLabel(bucket.rest)}，完成 ${bucket.completed} 次`} aria-pressed={selected === i} onfocus={() => selected = i} onpointerenter={() => selected = i} onclick={() => selected = selected === i ? null : i}>
        <span class="rest" style:height={`${bucket.rest / 60_000 / top * 100}%`}></span><span class="focus" style:height={`${bucket.focus / 60_000 / top * 100}%`}></span>
      </button><span class="label" aria-hidden="true">{i % (range === "day" ? 4 : range === "month" ? 5 : 1) === 0 || i === data.buckets.length - 1 ? bucket.label : ""}</span></div>{/each}</div>
    </div></div>
    <div class="chart-detail" aria-live="polite">{#if detail}{detail.detail} · 专注 {durationLabel(detail.focus)} · 休息 {durationLabel(detail.rest)} · 完成 {detail.completed} 次{:else if !data.focus && !data.rest}还没有用时记录，在菜单栏番茄钟点击“开始”后即可积累。{:else}点击、移到柱形上或按 Tab 查看每段用时。{/if}</div>
    <div class="footer"><div class="legend"><span><i class="focus"></i>专注</span><span><i class="rest"></i>休息</span></div><span class="current" role="status">{current}</span></div>
    <p class="note">暂停时间不计入；进行中的用时实时累计。停用插件保留历史，重新启用后可继续查看。</p>
  {:else}<p class="empty">{$feed.loading ? "正在读取番茄钟用时…" : "暂时无法读取用时记录"}</p>{/if}
</section>

<style>
  .pomodoro-report { background: var(--dash-panel, var(--surface)); border: 1px solid var(--line); border-radius: 14px; padding: 22px; margin: 22px 0; color: var(--fg); }
  .heading, .footer { display: flex; justify-content: space-between; align-items: center; gap: 16px; flex-wrap: wrap; }
  h2 { margin: 0; font-size: 17px; } .heading p, .note { margin: 6px 0 0; color: var(--fg-dim); font-size: 12px; }
  .ranges { display: flex; } .ranges button { padding: 6px 14px; cursor: pointer; }
  .totals { display: grid; grid-template-columns: repeat(3,minmax(0,1fr)); gap: 16px; margin: 24px 0; }
  .totals span { display: block; font-size: 12px; color: var(--fg-dim); margin-bottom: 8px; }
  .totals strong { font-size: 21px; font-weight: 650; } .totals small { font-size: 12px; font-weight: 400; }
  .chart-layout { display: grid; grid-template-columns: 50px minmax(0,1fr); gap: 8px; }
  .axis { display: flex; flex-direction: column; justify-content: space-between; height: 150px; text-align: right; color: var(--fg-dim); font-size: 11px; }
  .plot { position: relative; min-width: 0; } .grid { position: absolute; inset: 0 0 22px; display: flex; flex-direction: column; justify-content: space-between; pointer-events: none; } .grid i { border-top: 1px solid var(--line); }
  .bars { display: flex; gap: 5px; position: relative; } .column { flex: 1; min-width: 0; }
  .bar { height: 150px; width: 100%; border: 0; padding: 0 15%; background: transparent; display: flex; flex-direction: column; justify-content: flex-end; cursor: pointer; }
  .bar > span { display: block; width: 100%; flex-shrink: 0; } .focus { background: var(--dash-blue, var(--accent-button)); } .rest { background: var(--token-cache-read); }
  .bar:hover, .bar[aria-pressed="true"] { background: var(--hover); border-radius: 5px; } .bar:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .label { display: block; height: 22px; padding-top: 7px; text-align: center; font-size: 10px; color: var(--fg-dim); white-space: nowrap; }
  .chart-detail { color: var(--fg-muted); font-size: 12px; min-height: 18px; margin: 12px 0; }
  .legend { display: flex; gap: 16px; } .legend span { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--fg-dim); } .legend i { width: 9px; height: 9px; border-radius: 2px; }
  .current { font-size: 12px; color: var(--fg-muted); } .note { margin-top: 12px; line-height: 1.6; }
  .error { color: var(--danger); font-size: 12px; } .error button { color: var(--accent); background: var(--action-bg); border: 1px solid var(--line); border-radius: 5px; padding: 5px 10px; margin-left: 10px; }
  .empty { padding: 40px 0; color: var(--fg-dim); }
  @media (max-width: 620px) { .pomodoro-report { padding: 16px; } .totals { gap: 8px; } .totals strong { font-size: 16px; } .bar { padding-inline: 5%; } .ranges button { padding-inline: 10px; } }
</style>
