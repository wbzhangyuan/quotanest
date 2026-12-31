<script lang="ts">
  import { untrack } from "svelte";
  import type { CalendarPreferences } from "$protocol/CalendarPreferences";
  import ChoicePicker from "../../../packages/plugin-ui/src/ChoicePicker.svelte";
  import DatePicker from "../../../packages/plugin-ui/src/DatePicker.svelte";
  import { dateKey, type AppTimeZone } from "../../../packages/plugin-ui/src/lib/time-zone";
  import { weekdays, mondayOf } from "../../../packages/plugin-ui/src/lib/calendar-display";
  import { offsetDate } from "../../../packages/plugin-ui/src/lib/dashboard";
  let { options, saving = false, timeZone = null, onsave }: {
    options: CalendarPreferences; saving?: boolean; timeZone?: AppTimeZone;
    onsave: (options: CalendarPreferences) => Promise<void>;
  } = $props();
  const today = $derived(dateKey(new Date(), timeZone));
  let anchor = $state(untrack(() => options.bigWeekStart ?? today));
  $effect(() => { if (!saving) anchor = options.bigWeekStart ?? today; });
  const weekOptions = weekdays.map(day => ({ value: String(day.value), label: day.label }));
  const schedules = [{ value: "single", label: "单休" }, { value: "double", label: "双休" }, { value: "alternating", label: "大小周" }, { value: "custom", label: "自定义" }];
  const customRestDays = $derived(weekdays.filter(day => options.customRestWeekdays.includes(day.value)).map(day => day.label).join("、") || "无");
  const customWorkDays = $derived(weekdays.filter(day => !options.customRestWeekdays.includes(day.value)).map(day => day.label).join("、") || "无");
  const switches = [
    { key: "showLunar", label: "显示农历", help: "在日期下方显示农历日子，初一显示月份。" },
    { key: "showFestivals", label: "显示节日", help: "显示传统节日和常见纪念日，包括母亲节、父亲节、青年节。" },
    { key: "showWorkdays", label: "显示工作日", help: "按休息制度标记“班”和“休”。" },
    { key: "showOfficialHolidays", label: "显示法定调休", help: "显示官方放假与补班日期，优先于个人作息；关闭“显示工作日”时，仅标记官方安排日期。" },
  ] as const;
  function change(patch: Partial<CalendarPreferences>) { if (!saving) void onsave({ ...options, ...patch }); }
  function toggleHighlight(day: number, input: HTMLInputElement) {
    const highlighted = options.highlightedWeekdays.includes(day);
    change({ highlightedWeekdays: highlighted ? options.highlightedWeekdays.filter(value => value !== day) : [...options.highlightedWeekdays, day] });
    input.checked = highlighted;
  }
  function toggleCustomRest(day: number, input: HTMLInputElement) {
    const wasRest = options.customRestWeekdays.includes(day);
    change({ customRestWeekdays: wasRest ? options.customRestWeekdays.filter(value => value !== day) : [...options.customRestWeekdays, day] });
    // 以保存确认值显示，避免失败后原生勾选状态与已保存安排不一致。
    input.checked = wasRest;
  }
</script>

<section aria-label="日历显示设置">
  <div class="row" data-setting="calendar-week-start"><ChoicePicker id="calendar-week-start" label="每周开始于" value={String(options.weekStart)} options={weekOptions} disabled={saving} onchange={value => change({ weekStart: Number(value) })} /></div>
  <fieldset data-setting="calendar-highlight" disabled={saving}>
    <legend>高亮星期列</legend><p>可多选，使用柔和背景标记对应整列。</p>
    <div class="weekdays">{#each weekdays as day}<label><input type="checkbox" checked={options.highlightedWeekdays.includes(day.value)} onchange={event => toggleHighlight(day.value, event.currentTarget)}/>{day.label}</label>{/each}</div>
  </fieldset>
  {#each switches as item}
    <div class="switch-row" data-setting={`calendar-${item.key}`}><div><strong id={`calendar-${item.key}-label`}>{item.label}</strong><p>{item.help}</p></div><button class="switch" type="button" role="switch" aria-checked={options[item.key]} aria-labelledby={`calendar-${item.key}-label`} aria-busy={saving} disabled={saving} onclick={() => change({ [item.key]: !options[item.key] })}><span></span></button></div>
  {/each}
  <div class="row" data-setting="calendar-schedule"><ChoicePicker id="calendar-schedule" label="休息制度" value={options.workSchedule} options={schedules} disabled={saving} onchange={value => change({ workSchedule: value as CalendarPreferences["workSchedule"], ...(value === "alternating" && !options.bigWeekStart ? { bigWeekStart: today } : {}) })}/><p>单休：周日休息；双休：周六、周日休息。大小周按周一至周日计算，不随每周起始日改变。</p></div>
  {#if options.workSchedule === "alternating"}
    <fieldset class="anchor" disabled={saving} data-setting="calendar-big-week"><DatePicker id="calendar-big-week-date" label="大周参考日期" bind:value={anchor} {today} min="1900-02-01" max="2100-10-31" onchange={value => change({ bigWeekStart: value })}/><p>{mondayOf(anchor)} 至 {offsetDate(mondayOf(anchor), 6)} 为大周（双休），前后相邻周为小周（周日休息），依次交替。</p></fieldset>
  {/if}
  {#if options.workSchedule === "custom"}
    <fieldset disabled={saving} data-setting="calendar-custom-rest">
      <legend>自定义休息日</legend><p>勾选的星期为休息日，未勾选的星期为上班日，每周重复。</p>
      <div class="weekdays">{#each weekdays as day}<label><input type="checkbox" checked={options.customRestWeekdays.includes(day.value)} onchange={event => toggleCustomRest(day.value, event.currentTarget)}/>{day.label}</label>{/each}</div>
      <p aria-live="polite">上班：{customWorkDays}<br/>休息：{customRestDays}</p>
    </fieldset>
  {/if}
  <p class="note">农历、节日及法定调休无需日历权限。法定调休已核对 2024–2026 年国务院安排；未覆盖年份会提示。普通日期仅在“显示工作日”开启时按个人作息显示。</p>
</section>

<style>
  section { max-width: 760px; }
  .row { margin-bottom: 24px; }
  fieldset { min-width: 0; border: 0; margin: 0 0 24px; padding: 0; }
  legend, strong { font-size: 13px; font-weight: 600; }
  p { color: var(--fg-dim); font-size: 12px; line-height: 1.6; margin: 6px 0; }
  .weekdays { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 12px; }
  .weekdays label { display: flex; align-items: center; gap: 6px; padding: 8px 10px; border: 1px solid var(--line); border-radius: 7px; background: var(--action-bg); font-size: 12px; }
  input { accent-color: var(--accent); margin: 0; }
  input:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .switch-row { display: flex; justify-content: space-between; align-items: center; gap: 20px; padding: 15px 0; border-top: 1px solid var(--line); }
  .switch-row:last-of-type { margin-bottom: 20px; }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); cursor: pointer; }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  .switch:disabled { opacity: .5; cursor: default; }
  .switch:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .anchor { padding: 0 14px 12px; border: 1px solid var(--line); border-radius: 9px; }
  .note { border-top: 1px solid var(--line); padding-top: 12px; }
</style>
