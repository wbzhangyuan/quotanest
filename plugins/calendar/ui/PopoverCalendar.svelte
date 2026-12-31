<script lang="ts">
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { onMount, tick, untrack } from "svelte";
  import type { CalendarSnapshot } from "$protocol/CalendarSnapshot";
  import type { CalendarPreferences } from "$protocol/CalendarPreferences";
  import { defaultCalendarPreferences, orderedWeekdays, weekdayOf, calendarDayDetails, hasOfficialHolidayData } from "../../../packages/plugin-ui/src/lib/calendar-display";
  import CollapsibleSection from "../../../packages/plugin-ui/src/CollapsibleSection.svelte";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";

  import { monthDays, shiftMonth } from "../../../packages/plugin-ui/src/lib/date-picker";
  import { dateKey, effectiveTimeZone } from "../../../packages/plugin-ui/src/lib/time-zone";
  import { offsetDate } from "../../../packages/plugin-ui/src/lib/dashboard";
  import { accessibleDate, calendarRange, eventsOnDay } from "../../../packages/plugin-ui/src/lib/calendar";
  let { context, now, timeZone = null, refreshKey = 0, options = defaultCalendarPreferences }: { context: PluginContext; now: Date; timeZone?: string | null; refreshKey?: number; options?: CalendarPreferences } = $props();
  const { calendarEvents } = createHostClient(untrack(() => context));
  const today = $derived(dateKey(now, timeZone));
  let selected = $state(untrack(() => dateKey(now, timeZone)));
  let month = $state(untrack(() => selected.slice(0, 7)));
  let fullMonth = $state(false);
  let grid = $state<HTMLTableElement | null>(null);
  const days = $derived(monthDays(month, options.weekStart));
  const weekdays = $derived(orderedWeekdays(options.weekStart));
  const details = $derived(new Map(days.map(day => [day, calendarDayDetails(day, options)])));
  const selectedDetails = $derived(details.get(selected));
  const detailText = $derived(
    selectedDetails
      ? [selectedDetails.lunarFull, selectedDetails.festivals.join("、"), workDescription(selectedDetails)].filter(Boolean).join(" · ")
      : "",
  );
  const collapsedSummary = $derived(
    selectedDetails
      ? ([selectedDetails.lunarFull, workDescription(selectedDetails)].filter(Boolean).join(" · ") || accessibleDate(selected))
      : accessibleDate(selected),
  );
  const annotated = $derived(options.showLunar || options.showFestivals || options.showWorkdays || options.showOfficialHolidays);
  const officialDataMissing = $derived(options.showOfficialHolidays && !hasOfficialHolidayData(Number(month.slice(0, 4))));
  function workDescription(info: ReturnType<typeof calendarDayDetails>) {
    return info.officialHoliday || (info.workLabel === "休" ? "休息日" : info.workLabel ? "工作日" : "");
  }
  function dayLabel(day: string) {
    const info = details.get(day)!;
    return [accessibleDate(day), info.lunarFull, info.festivals.join("、"), workDescription(info), marked.has(day) ? "有日程" : ""].filter(Boolean).join("，");
  }
  const weeks = $derived(fullMonth ? [0, 1, 2, 3, 4, 5] : [Math.floor(Math.max(0, days.indexOf(selected)) / 7)]);
  const range = $derived(calendarRange(days, timeZone));
  const monthLabel = $derived(`${month.slice(0, 4)}年${Number(month.slice(5))}月`);
  let snapshot = $state<CalendarSnapshot | null>(null);
  let loading = $state(false);
  let error = $state("");
  let revision = 0;
  let disposed = false;
  const events = $derived(snapshot?.events ?? []);
  const selectedEvents = $derived(eventsOnDay(events, selected, timeZone));
  const marked = $derived(new Set(days.filter(day => eventsOnDay(events, day, timeZone).length > 0)));
  const authorized = $derived(snapshot?.access === "authorized");
  const time = (value: number) => new Intl.DateTimeFormat("zh-CN", { timeZone: effectiveTimeZone(timeZone), hour: "2-digit", minute: "2-digit", hourCycle: "h23" }).format(new Date(value));

  async function load(requestAccess = false) {
    const version = ++revision;
    const [start, end] = range;
    loading = true; error = "";
    try {
      const next = await calendarEvents(start, end, requestAccess);
      if (!disposed && version === revision) { snapshot = next; error = next.error ?? ""; }
    } catch (cause) {
      if (!disposed && version === revision) { snapshot = null; error = `读取日程失败：${String(cause)}`; }
    } finally { if (!disposed && version === revision) loading = false; }
  }
  $effect(() => {
    void range; void refreshKey;
    untrack(() => { snapshot = null; void load(); });
  });
  onMount(() => {
    const timer = setInterval(() => { if (authorized && !loading) void load(); }, 60_000);
    return () => { disposed = true; revision++; clearInterval(timer); };
  });
  function choose(day: string) { selected = day; month = day.slice(0, 7); }
  async function navigate(event: KeyboardEvent, day: string) {
    const delta: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 };
    const next = event.key in delta ? offsetDate(day, delta[event.key])
      : event.key === "PageUp" ? shiftMonth(day, -1) : event.key === "PageDown" ? shiftMonth(day, 1) : null;
    if (!next || next < "1900-02-01" || next > "2100-10-31") return;
    event.preventDefault(); choose(next); await tick();
    grid?.querySelector<HTMLButtonElement>(`[data-date="${next}"]`)?.focus();
  }
</script>

<CollapsibleSection id="calendar" title="日历" icon="calendar" summary={collapsedSummary}>
  {#snippet trailing()}
    <div class="calendar-navigation"><button class="today-button" type="button" onclick={() => choose(today)}>今天</button>
      <div class="arrows"><button class="previous" aria-label="上个月" disabled={month <= "1900-02"} onclick={() => choose(shiftMonth(selected, -1))}><Icon name="chevron" size={12}/></button><button aria-label="下个月" disabled={month >= "2100-10"} onclick={() => choose(shiftMonth(selected, 1))}><Icon name="chevron" size={12}/></button></div>
    </div>
  {/snippet}
  <div class="calendar-layout">
    <div class="month-panel">
      <div class="month-heading">
        <button class="month-toggle" type="button" aria-label={fullMonth ? "收起月历" : "展开月历"} aria-expanded={fullMonth} onclick={() => fullMonth = !fullMonth}><strong aria-live="polite">{monthLabel}</strong><span class:expanded={fullMonth}><Icon name="chevron" size={11}/></span></button>
        {#if detailText}<span class="day-details">{detailText}</span>{/if}
      </div>
      <table class="month" bind:this={grid} aria-label={monthLabel}>
        <thead><tr>{#each weekdays as day}<th scope="col" class:highlight={options.highlightedWeekdays.includes(day.value)}>{day.short}</th>{/each}</tr></thead>
        <tbody>{#each weeks as week}<tr>
          {#each days.slice(week * 7, week * 7 + 7) as day}
            {@const info = details.get(day)!}
            <td class:highlight={options.highlightedWeekdays.includes(weekdayOf(day))}>
              <button class="day" class:annotated class:other-month={day.slice(0, 7) !== month} class:today={day === today}
                class:has-events={marked.has(day)} data-date={day} aria-label={dayLabel(day)} title={dayLabel(day)}
                aria-pressed={selected === day} aria-current={day === today ? "date" : undefined}
                tabindex={selected === day ? 0 : -1} onclick={() => choose(day)} onkeydown={(event) => void navigate(event, day)}>
                <span class="day-number">{Number(day.slice(8))}{#if info.workLabel}<span class="work-label" class:rest={info.workLabel === "休"}>{info.workLabel}</span>{/if}</span>
                {#if options.showLunar}<small>{info.lunar}</small>{/if}
                {#if options.showFestivals && info.festivals[0]}<small class="festival">{info.festivals[0]}</small>{/if}
              </button>
            </td>
          {/each}
        </tr>{/each}</tbody>
      </table>
      {#if officialDataMissing}<p class="work-note" role="status">{month.slice(0, 4)} 年法定调休数据尚未内置，{options.showWorkdays ? "按个人作息显示" : "暂不显示调休标记"}。</p>{/if}
    </div>

    <div class="agenda-panel" aria-busy={loading}>
      {#if !loading && !error && (snapshot?.access === "notDetermined" || snapshot?.access === "writeOnly" || snapshot?.access === "denied" || snapshot?.access === "restricted")}
        <div class="agenda-banner">
          <div class="agenda-banner-copy">
            <strong>{selected === today ? "今日" : "日程"} {Number(selected.slice(5, 7))}月{Number(selected.slice(8))}日</strong>
            {#if snapshot?.access === "notDetermined" || snapshot?.access === "writeOnly"}
              <p class="note">允许访问日历后，查看 macOS 日程。</p>
            {:else}
              <p class="note">日历访问未获允许。请在系统设置 → 隐私与安全性 → 日历中允许 QuotaNest 访问。</p>
            {/if}
          </div>
          {#if snapshot?.access === "notDetermined" || snapshot?.access === "writeOnly"}
            <button class="access-button" type="button" onclick={() => void load(true)}>允许读取日历</button>
          {:else}
            <button class="access-button" type="button" onclick={() => void load()}>重新检查权限</button>
          {/if}
        </div>
      {:else}
        <div class="agenda-heading">
          <strong>{selected === today ? "今日" : "日程"} {Number(selected.slice(5, 7))}月{Number(selected.slice(8))}日</strong>
          {#if authorized}<button class="refresh-btn" type="button" disabled={loading} aria-label="刷新日程" onclick={() => void load()}><Icon name="refresh" size={13}/></button>{/if}
        </div>
        <div class="agenda">
          {#if loading}<p class="note" role="status">正在读取日程…</p>
          {:else if error}<div class="error-row"><p class="error" role="alert">{error}</p><button class="access-button" type="button" onclick={() => void load()}>重试</button></div>
          {:else if snapshot?.access === "unsupported"}<p class="note">macOS 日程在 Mac 上可用。</p>
          {:else if authorized}
            {#if selectedEvents.length === 0}<p class="note">当天暂无日程</p>{/if}
            {#each selectedEvents as event}
              <div class="event"><span class="event-dot" aria-hidden="true"></span><div><strong>{event.title}</strong><small>{event.calendar}{event.location ? ` · ${event.location}` : ""}</small></div><span class="event-time">{event.allDay ? "全天" : `${time(event.start)}–${time(event.end)}`}</span></div>
            {/each}
            {#if snapshot?.truncated}<p class="note">当前范围日程较多，仅显示前 2,000 项。</p>{/if}
          {/if}
        </div>
      {/if}
    </div>
  </div>
</CollapsibleSection>

<style>
  button { border: 1px solid transparent; border-radius: 6px; background: transparent; color: var(--fg-muted); cursor: pointer; padding: 3px 6px; }
  button:hover:not(:disabled) { background: var(--hover); color: var(--fg); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  button:disabled { opacity: .45; cursor: default; }
  .calendar-navigation { display: flex; align-items: center; gap: 6px; }
  .today-button { font-size: 11px; font-weight: 550; padding: 2px 9px; border-color: var(--popover-card-line, var(--line)); background: var(--popover-inset, var(--action-bg)); color: var(--fg); }
  .arrows { display: inline-flex; align-items: center; border: 1px solid var(--popover-card-line, var(--line)); border-radius: 6px; background: var(--popover-inset, var(--action-bg)); }
  .arrows button { display: grid; place-items: center; padding: 3.5px 4px; border: 0; border-radius: 5px; }
  .calendar-layout { display: flex; flex-direction: column; gap: 9px; padding-top: 10px; }
  .month-heading { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 7px; }
  .month-toggle { display: inline-flex; align-items: center; gap: 4px; padding: 0; font-size: 12.5px; color: var(--fg); }
  .month-toggle strong { font-weight: 700; }
  .month-toggle span { display: flex; transform: rotate(90deg); }
  .month-toggle span.expanded { transform: rotate(-90deg); }
  .previous { transform: rotate(180deg); }
  .day-details { font-size: 11px; color: var(--fg-dim); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .month { width: 100%; table-layout: fixed; border-collapse: separate; border-spacing: 4px 3px; margin: 0 -4px; width: calc(100% + 8px); text-align: center; }
  th { font-size: 10px; font-weight: 500; color: var(--fg-dim); padding: 2px 0 4px; border-radius: 6px; }
  td { padding: 0; border-radius: 10px; }
  td.highlight { background: var(--calendar-highlight, var(--action-bg)); }
  th.highlight { color: var(--fg-muted); }
  .day { position: relative; width: 100%; min-height: 36px; padding: 5px 2px 6px; border-radius: 10px; font-variant-numeric: tabular-nums; color: var(--fg); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 2px; }
  .day.annotated { min-height: 48px; }
  .day.other-month { color: var(--fg-dim); opacity: .5; }
  .day.today { color: var(--accent); font-weight: 700; }
  .day[aria-pressed="true"] { background: var(--accent-button, var(--accent)); color: var(--accent-on-button, #ffffff); opacity: 1; box-shadow: 0 3px 10px rgb(10 89 247 / 0.25); }
  .day[aria-pressed="true"]:hover { background: var(--accent-button, var(--accent)); color: var(--accent-on-button, #ffffff); }
  .day.has-events::after { content: ""; position: absolute; width: 3.5px; height: 3.5px; border-radius: 50%; background: currentColor; bottom: 3px; left: calc(50% - 1.75px); }
  .day-number { display: inline-flex; align-items: flex-start; justify-content: center; font-size: 13.5px; font-weight: 700; line-height: 1.15; }
  .day small { display: block; max-width: 100%; line-height: 1.25; font-size: 9.5px; color: var(--fg-dim); overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .day .festival { color: var(--calendar-festival, var(--fg-muted)); font-size: 8.5px; }
  .day[aria-pressed="true"] small { color: inherit; opacity: .9; }
  .work-label { margin-left: 2px; font-size: 8.5px; font-weight: 600; color: var(--fg-dim); line-height: 1; }
  .work-label.rest { color: var(--calendar-rest, var(--token-cache-read)); }
  .day[aria-pressed="true"] .work-label { color: inherit; opacity: .92; }
  .work-note { font-size: 10px; color: var(--fg-dim); line-height: 1.5; margin: 5px 0 0; overflow-wrap: anywhere; }

  .agenda-panel { min-width: 0; padding: 9px 11px; border-radius: 10px; background: var(--popover-inset, var(--action-bg)); border: 1px solid var(--popover-inset-line, var(--line)); }
  .agenda-banner { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .agenda-banner-copy { min-width: 0; }
  .agenda-banner-copy strong, .agenda-heading strong { font-size: 12px; font-weight: 700; color: var(--fg); }
  .agenda-heading { display: flex; align-items: center; justify-content: space-between; margin-bottom: 5px; }
  .refresh-btn { display: grid; place-items: center; padding: 3px; }
  .agenda { max-height: 156px; overflow-y: auto; scrollbar-width: thin; }
  .note, .error { font-size: 11px; color: var(--fg-muted); line-height: 1.45; margin: 2px 0 0; }
  .error { color: var(--danger); }
  .error-row { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .access-button { flex: none; padding: 5.5px 11px; border-radius: 8px; background: var(--popover-accent-soft, var(--dot-ring)); color: var(--accent); font-size: 11px; font-weight: 600; white-space: nowrap; }
  .access-button:hover:not(:disabled) { background: var(--hover); color: var(--accent); }
  .event { display: flex; align-items: baseline; flex-wrap: wrap; column-gap: 6px; padding: 6px 8px; margin-top: 5px; border-radius: 7px; background: var(--popover-subtile, var(--surface)); border: 1px solid var(--popover-subtile-line, var(--line)); }
  .event-time { font-size: 10px; font-variant-numeric: tabular-nums; color: var(--fg-dim); margin-left: auto; }
  .event-dot { width: 7px; height: 7px; border-radius: 50%; background: var(--token-cache-read); flex: none; }
  .event div { min-width: 0; }
  .event strong { font-size: 11px; font-weight: 600; overflow-wrap: anywhere; }
  .event small { display: block; font-size: 9.5px; color: var(--fg-dim); margin-top: 1px; overflow-wrap: anywhere; }
</style>
