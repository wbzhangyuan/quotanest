<script lang="ts">
  import { untrack, onMount } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import SettingsFrame from "../../../packages/plugin-ui/src/SettingsFrame.svelte";
  import { popoverItems } from "../../../packages/plugin-ui/src/lib/popover-display";
  let { context }: { context: PluginContext } = $props();
  const client = createHostClient(untrack(() => context));
  import CalendarSettings from "./CalendarSettings.svelte";
  import PopoverCalendar from "./PopoverCalendar.svelte";
  import { defaultCalendarPreferences } from "../../../packages/plugin-ui/src/lib/calendar-display";
  let now = $state(new Date());
  let refreshKey = $state(0);
  onMount(() => {
    let disposed = false; const off: (() => void)[] = [];
    const refresh = () => { if (!disposed) { now = new Date(); refreshKey++; } };
    const keep = (stop: () => void) => disposed ? stop() : off.push(stop);
    void client.onWindowFocus(refresh).then(keep).catch(() => {});
    void client.onRefresh(refresh).then(keep).catch(() => {});
    const timer = setInterval(() => now = new Date(), 30000);
    return () => { disposed = true; clearInterval(timer); off.forEach(stop => stop()); };
  });
</script>
<SettingsFrame {context}>
 {#snippet children(settings,saving,save)}
  {#if context.contribution.id === "card"}<PopoverCalendar {context} {now} {refreshKey} timeZone={settings.preferences.timeZone} options={settings.preferences.calendar} />
  {:else if context.contribution.page === "calendar"}<CalendarSettings options={settings.preferences.calendar ?? defaultCalendarPreferences} {saving} timeZone={settings.preferences.timeZone} onsave={options => save(() => client.setCalendarPreferences(options))} />
  {:else}<section aria-label="日历显示"><div class="display-table popover-table" role="table" aria-label="日历显示" aria-busy={saving}>
   <div class="table-row table-head" role="row"><span role="columnheader">功能</span><span role="columnheader">显示</span></div>
   <div class="table-row" role="row" data-setting="plugin-display-calendar"><div class="item-label" role="rowheader"><span id="popover-item-calendar">显示日历</span><small>月历与 macOS 日程</small></div><div class="toggle-cell" role="cell"><button class="switch" type="button" role="switch" disabled={saving} aria-checked={popoverItems(settings.preferences).calendar} aria-labelledby="popover-item-calendar" onclick={() => void save(() => client.setPopoverItems({ ...popoverItems(settings.preferences), calendar: !popoverItems(settings.preferences).calendar }))}><span></span></button></div></div>
  </div><p class="note">控制弹窗日历卡片的显示，可单独展开或收起；只在授权后读取本机日程。需要停止功能时，请停用插件。</p></section>{/if}
 {/snippet}
</SettingsFrame>
<style>
 p { font-size: 14px; line-height: 1.65; color: var(--fg-dim); }
  .table-row { display: grid; grid-template-columns: minmax(0, 1fr) 164px 58px; align-items: center; gap: 24px; min-height: 57px; border-bottom: 1px solid var(--line); }
  .table-head { min-height: 40px; border-top: 1px solid var(--line); color: var(--fg-dim); font-size: 13px; }
  .table-head span:last-child { text-align: right; padding-right: 8px; }
  .table-head span:nth-child(2) { padding-left: 12px; }
  .item-label { display: flex; align-items: baseline; flex-wrap: wrap; gap: 8px; font-size: 16px; padding: 10px 0; }
  small { font-size: 13px; color: var(--fg-dim); }
  .toggle-cell { display: flex; justify-content: flex-end; }
  .note { margin-top: 17px; }
  .popover-table { margin-top: 20px; }
  .popover-table :global(.table-row) { grid-template-columns: minmax(0, 1fr) 58px; }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); transition: transform 120ms ease; }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  button:disabled { cursor: default; opacity: 0.5; }

  @media (prefers-reduced-motion: reduce) { .switch span { transition: none; } }
</style>
