<script lang="ts">
  import { tick, untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { createHistoryLoader } from "../../../packages/plugin-ui/src/lib/history-loader";
  import type { DashboardItems } from "$protocol/DashboardItems";
  import type { TokenBucket } from "$protocol/TokenBucket";
  import { formatOverviewTokens } from "../../../packages/plugin-ui/src/lib/usage-history";
  import { tokenActivityPlan, tokenActivityTotals, tokenActivityLevel } from "./token-activity";

  let { context, today, timeZone = null, vendor = "all", allowedVendors, refreshKey }: {
    context: PluginContext; today: string; timeZone?: string | null; vendor?: string; allowedVendors?: DashboardItems; refreshKey: unknown;
  } = $props();
  const ipc = createHostClient(untrack(() => context));
  const loader = createHistoryLoader(ipc.usageHistory);
  const plan = $derived(tokenActivityPlan(today, timeZone));
  const key = $derived(JSON.stringify([plan.from, plan.to, timeZone]));
  let history = $state.raw<TokenBucket[] | null>(null);
  let acceptedKey = $state("");
  let error = $state("");
  let loading = $state(true);
  let retry = $state(0);
  let lastRetry = 0;
  let selected = $state<number | null>(null);
  let focusedIndex = $state(0);
  let grid = $state<HTMLDivElement>();
  const ready = $derived(history !== null && acceptedKey === key && !error);
  const totals = $derived(tokenActivityTotals(history ?? [], plan, vendor, timeZone, allowedVendors));
  const peak = $derived(Math.max(0, ...totals.map(value => value ?? 0)));
  const total = $derived(totals.reduce<number>((sum, value) => sum + (value ?? 0), 0));
  const selectedDay = $derived(selected === null ? null : plan.cells[selected]);
  const months = $derived(plan.cells.filter((_, index) => index % 7 === 0).map((cell, index, weeks) =>
    index === 0 || cell.day.slice(0, 7) !== weeks[index - 1].day.slice(0, 7) ? `${Number(cell.day.slice(5, 7))}月` : ""));

  $effect(() => {
    const queryKey = key;
    void refreshKey;
    const force = retry !== lastRetry;
    lastRetry = retry;
    let disposed = false;
    loading = true;
    const reason = force ? "retry" : loader.state.acceptedKey === queryKey ? "report" : "range";
    void loader.load(queryKey, plan.from, plan.to, reason).then(() => {
      if (disposed) return;
      history = loader.state.data;
      acceptedKey = loader.state.acceptedKey;
      error = loader.state.error;
      loading = false;
    });
    return () => { disposed = true; };
  });
  $effect(() => { key; vendor; selected = null; focusedIndex = plan.cells.findIndex(cell => cell.day === today); });

  async function navigate(event: KeyboardEvent, index: number) {
    const last = plan.cells.findLastIndex(cell => !cell.future);
    const next = event.key === "ArrowUp" ? index - 1 : event.key === "ArrowDown" ? index + 1
      : event.key === "ArrowLeft" ? index - 7 : event.key === "ArrowRight" ? index + 7
      : event.key === "Home" ? 0 : event.key === "End" ? last : null;
    if (next === null) return;
    event.preventDefault();
    focusedIndex = Math.max(0, Math.min(last, next));
    selected = focusedIndex;
    await tick();
    grid?.querySelector<HTMLButtonElement>(`[data-index="${focusedIndex}"]`)?.focus();
  }
</script>

<section class="activity" aria-labelledby="token-activity-heading" aria-busy={loading}>
  <header><h2 id="token-activity-heading">Token 活动</h2><span>近 13 周</span></header>
  <div class="summary"><strong>{ready ? formatOverviewTokens(total) : "—"}</strong><span>Token</span></div>
  {#if error}<div class="state" role="alert">{error}<button disabled={loading} onclick={() => retry++}>{loading ? "正在读取…" : "重试"}</button></div>
  {:else if !ready}<p class="state" role="status">正在读取活动记录…</p>
  {:else}
    <div class="calendar">
      <div class="months" aria-hidden="true">{#each months as month}<span>{month}</span>{/each}</div>
      <div class="weekdays" aria-hidden="true">{#each ["一", "", "三", "", "五", "", "日"] as label}<span>{label}</span>{/each}</div>
      <div class="days" bind:this={grid} role="group" aria-label="每日 Token 用量热点图，每列一周，从周一到周日">
        {#each plan.cells as cell, index}
          {@const value = totals[index]}
          {#if cell.future}<span class="day future" aria-hidden="true"></span>
          {:else}<button class="day" class:selected={selected === index} data-level={tokenActivityLevel(value!, peak)} data-index={index}
            tabindex={focusedIndex === index ? 0 : -1} aria-label={`${cell.day}：${formatOverviewTokens(value!)} Token`}
            onpointerenter={() => selected = index} onpointerleave={() => selected = null}
            onfocus={() => { focusedIndex = index; selected = index; }} onblur={() => selected = null}
            onclick={() => { focusedIndex = index; selected = index; }} onkeydown={event => void navigate(event, index)}></button>{/if}
        {/each}
      </div>
    </div>
    <p class="detail" role="status">{selectedDay ? `${selectedDay.day} · ${formatOverviewTokens(totals[selected!]!)} Token` : peak ? "移到日格上查看用量" : "这段时间暂无 Token 用量"}</p>
    <div class="legend" aria-label="颜色越深，Token 使用量越大"><span>少</span>{#each [0, 1, 2, 3, 4] as level}<i class="day" data-level={level}></i>{/each}<span>多</span></div>
  {/if}
  <p class="note">按应用时区统计 · 每格一天</p>
</section>

<style>
  .activity { min-width: 0; height: 100%; box-sizing: border-box; display: flex; flex-direction: column; padding: 12px 15px; border: 1px solid var(--line); border-radius: 7px; background: var(--dash-panel); color: var(--fg); }
  header { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
  h2 { font-size: 15px; line-height: 1.4; margin: 0; font-weight: 700; }
  header > span, .summary > span, .months, .weekdays, .legend, .note { color: var(--fg-muted); font-size: 10px; }
  .summary { display: flex; align-items: baseline; gap: 6px; margin: 14px 0 18px; }
  .summary strong { font-size: 24px; font-weight: 750; line-height: 1.2; font-variant-numeric: tabular-nums; }
  .calendar { display: grid; grid-template-columns: 14px minmax(0, 1fr); gap: 5px; margin-block: auto; }
  .months { grid-column: 2; display: grid; grid-template-columns: repeat(13, minmax(0, 1fr)); gap: 3px; padding-bottom: 2px; white-space: nowrap; }
  .weekdays { display: grid; grid-template-rows: repeat(7, minmax(0, 1fr)); gap: 3px; align-items: center; }
  .days { display: grid; grid-template-rows: repeat(7, minmax(0, 1fr)); grid-auto-flow: column; grid-template-columns: repeat(13, minmax(0, 1fr)); gap: 3px; }
  .day { display: block; min-width: 0; width: 100%; aspect-ratio: 1; border: 0; border-radius: 3px; padding: 0; background: var(--bg); }
  .day[data-level="1"] { background: color-mix(in srgb, var(--accent) 22%, var(--bg)); }
  .day[data-level="2"] { background: color-mix(in srgb, var(--accent) 45%, var(--bg)); }
  .day[data-level="3"] { background: color-mix(in srgb, var(--accent) 72%, var(--bg)); }
  .day[data-level="4"] { background: var(--accent); }
  button.day { cursor: pointer; }
  button.day.selected, button.day:focus-visible { outline: 2px solid var(--fg); outline-offset: 1px; }
  .future { visibility: hidden; }
  .detail { min-height: 30px; font-size: 11px; color: var(--fg-muted); overflow-wrap: anywhere; margin: 14px 0 6px; }
  .legend { display: flex; align-items: center; justify-content: flex-end; gap: 4px; }
  .legend .day { width: 10px; flex: none; }
  .note { margin: 12px 0 0; }
  .state { flex: 1; display: flex; flex-direction: column; align-items: flex-start; justify-content: center; gap: 12px; color: var(--fg-muted); font-size: 12px; overflow-wrap: anywhere; min-height: 160px; }
  [role="alert"] { color: var(--danger); }
  .state button { color: var(--fg); background: var(--dash-panel); border: 1px solid var(--line); border-radius: 6px; padding: 6px 12px; }
  .state button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .state button:disabled { opacity: .5; }
  @media (max-width: 1100px) { .calendar { width: min(100%, 450px); align-self: center; } .summary { margin-bottom: 12px; } }
</style>
