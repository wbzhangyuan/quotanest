<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient, type MemorySnapshot } from "../../../packages/plugin-sdk/src/host";
  import CollapsibleSection from "../../../packages/plugin-ui/src/CollapsibleSection.svelte";
  import { memoryText } from "./memory";

  let { context }: { context: PluginContext } = $props();
  const client = createHostClient(untrack(() => context));
  let snapshot = $state<MemorySnapshot | null>(null);
  let pending = $state(false);
  let error = $state("");
  let reload = $state<() => void>(() => {});
  const ramPct = $derived(snapshot?.ram == null ? null : Math.max(0, Math.min(100, Math.round(snapshot.ram))));
  const badge = $derived(ramPct === null ? "—" : `${ramPct}% 已使用`);
  const maxBytes = $derived(Math.max(1, ...(snapshot?.programs?.map(program => program.bytes) ?? [])));

  onMount(() => {
    let disposed = false;
    const off: (() => void)[] = [];
    async function load() {
      if (disposed || pending || document.hidden) return;
      pending = true;
      try {
        const next = await client.memorySnapshot();
        if (!disposed) { snapshot = next; error = ""; }
      } catch (cause) {
        if (!disposed) { snapshot = null; error = `读取内存失败：${String(cause)}`; }
      } finally { if (!disposed) pending = false; }
    }
    reload = () => { void load(); };
    function keep(stop: () => void) { if (disposed) stop(); else off.push(stop); }
    void (async () => {
      try {
        keep(await client.onWindowFocus(reload));
        if (!disposed) keep(await client.onRefresh(reload));
      } catch (cause) {
        if (!disposed) error = `订阅内存刷新失败：${String(cause)}`;
      }
    })();
    const timer = setInterval(reload, 2000);
    document.addEventListener("visibilitychange", reload);
    reload();
    return () => { disposed = true; clearInterval(timer); document.removeEventListener("visibilitychange", reload); off.forEach(stop => stop()); };
  });
</script>

<CollapsibleSection id="system-memory" title="内存" icon="memory" {badge}>
  <div class="memory-detail" aria-busy={pending}>
    <div class="mem-summary">
      <div class="mem-usage">
        <div class="mem-bar-top">
          <span class="mem-bar-lbl">内存使用率</span>
          <strong class="mem-bar-val">{ramPct === null ? "—" : `${ramPct}%`}</strong>
        </div>
        <div class="mem-track" role="progressbar" aria-label="内存使用率" aria-valuenow={ramPct ?? 0} aria-valuemin={0} aria-valuemax={100} aria-valuetext={badge}>
          <div class="mem-fill" style:transform={`scaleX(${(ramPct ?? 0) / 100})`}></div>
        </div>
      </div>
      <div class="swap-box">
        <span class="swap-lbl">已使用的交换内存</span>
        <strong class="swap-val">{memoryText(snapshot?.swapUsedBytes)}</strong>
      </div>
    </div>
    {#if error}
      <p class="error" role="alert">{error}<button type="button" disabled={pending} onclick={reload}>{pending ? "正在读取…" : "重试"}</button></p>
    {:else if !snapshot}
      <p class="notice" role="status">正在读取内存…</p>
    {:else if snapshot.programs === null}
      <p class="notice">无法读取程序内存占用</p>
    {:else if snapshot.programs.length === 0}
      <p class="notice">暂无可读取的程序</p>
    {:else}
      <table aria-label="程序内存占用排行">
        <colgroup><col class="col-proc" /><col class="col-bar" /><col class="col-size" /></colgroup>
        <thead><tr><th scope="col">程序</th><th scope="col" colspan="2">内存占用 Top 5</th></tr></thead>
        <tbody>
          {#each snapshot.programs as program, index}
            {@const share = Math.max(4, Math.min(100, Math.round((program.bytes / maxBytes) * 100)))}
            <tr>
              <th scope="row" class="proc-cell"><div class="proc-wrap"><span class="rank" class:top1={index === 0} aria-hidden="true">{index + 1}</span><span class="name" title={program.name}>{program.name}</span></div></th>
              <td class="bar-cell" aria-hidden="true"><div class="proc-track"><div class="proc-fill" class:top1={index === 0} style:transform={`scaleX(${share / 100})`}></div></div></td>
              <td class="size-cell">{memoryText(program.bytes)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="hint">同一应用的多个进程合并显示</p>
    {/if}
  </div>
</CollapsibleSection>

<style>
  .memory-detail { margin-top: 10px; color: var(--fg); }
  .mem-summary { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 12px; align-items: center; padding: 9.5px 11px; border-radius: 10px; background: var(--popover-inset, var(--action-bg)); border: 1px solid var(--popover-inset-line, var(--line)); }
  .mem-bar-top { display: flex; align-items: baseline; justify-content: space-between; gap: 8px; margin-bottom: 5.5px; }
  .mem-bar-lbl { font-size: 11px; font-weight: 600; color: var(--fg-muted); }
  .mem-bar-val { font-size: 12px; font-weight: 750; color: var(--fg); }
  .mem-track { height: 6.5px; border-radius: 999px; background: var(--track); overflow: hidden; }
  .mem-fill { height: 100%; border-radius: inherit; background: var(--memory-bar-fill, var(--accent)); transform-origin: left; transition: transform 0.2s ease-out; }
  .swap-box { display: flex; flex-direction: column; align-items: flex-end; padding-left: 12px; border-left: 1px solid var(--popover-inset-line, var(--line)); text-align: right; }
  .swap-lbl { font-size: 10px; color: var(--fg-dim); white-space: nowrap; }
  .swap-val { font-size: 14px; font-weight: 750; color: var(--fg); margin-top: 2px; }
  strong, td { font-variant-numeric: tabular-nums; white-space: nowrap; }
  table { width: 100%; border-collapse: separate; border-spacing: 0 3px; table-layout: fixed; font-size: 12px; margin-top: 8px; }
  .col-proc { width: 132px; }
  .col-bar { width: auto; }
  .col-size { width: 70px; }
  thead th { padding: 2px 4px 4px; color: var(--fg-dim); font-size: 10.5px; font-weight: 600; text-align: left; }
  thead th:last-child { text-align: right; }
  tbody tr { background: transparent; }
  tbody tr:nth-child(odd) td, tbody tr:nth-child(odd) th { background: var(--memory-row-stripe, transparent); }
  tbody th, tbody td { padding: 5px 6px; vertical-align: middle; }
  tbody th:first-child { border-radius: 7px 0 0 7px; }
  tbody td:last-child { border-radius: 0 7px 7px 0; }
  .proc-cell { text-align: left; font-weight: 600; }
  .proc-wrap { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .rank { width: 18px; height: 18px; border-radius: 5px; background: var(--popover-pill-neutral-bg, var(--action-bg)); color: var(--popover-pill-neutral-fg, var(--fg-muted)); font-size: 10.5px; font-weight: 700; display: inline-flex; align-items: center; justify-content: center; flex: none; font-variant-numeric: tabular-nums; }
  .rank.top1 { background: var(--popover-accent-soft, var(--dot-ring)); color: var(--accent); }
  .name { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; font-size: 12px; color: var(--fg); }
  .bar-cell { padding-left: 4px; padding-right: 8px; }
  .proc-track { height: 5px; border-radius: 999px; background: var(--track); overflow: hidden; }
  .proc-fill { height: 100%; border-radius: inherit; background: var(--memory-proc-bar, var(--accent)); transform-origin: left; transition: transform 0.2s ease-out; }
  .proc-fill.top1 { background: var(--accent); }
  .size-cell { text-align: right; font-weight: 700; font-size: 12px; color: var(--fg); }
  .hint, .notice, .error { font-size: 10.5px; line-height: 1.5; margin: 7px 0 0; }
  .hint, .notice { color: var(--fg-dim); }
  .error { color: var(--danger); overflow-wrap: anywhere; }
  button { margin-left: 8px; padding: 4px 8px; border: 1px solid var(--line); border-radius: 6px; color: var(--fg); background: var(--surface); cursor: pointer; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  button:disabled { opacity: 0.5; cursor: default; }
  @media (prefers-reduced-motion: reduce) { .mem-fill, .proc-fill { transition: none; } }
</style>
