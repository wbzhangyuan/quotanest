<script lang="ts">
  import { onMount, tick } from "svelte";
  import Icon from "./Icon.svelte";
  import { offsetDate } from "./lib/dashboard";
  import { dateAllowed, monthDays, shiftMonth } from "./lib/date-picker";

  let { id, label, value = $bindable(), today, min, max, onchange }: {
    id: string; label: string; value: string; today: string; min?: string; max?: string; onchange?: (value: string) => void;
  } = $props();
  let field: HTMLDivElement;
  let trigger: HTMLButtonElement;
  let panel = $state<HTMLDivElement>();
  let expanded = $state(false);
  let active = $state("");
  let month = $state("");
  let placement = $state({ left: 0, top: 0, width: 288, height: 360 });
  const days = $derived(month ? monthDays(month) : []);
  const monthLabel = $derived(month ? `${Number(month.slice(0, 4))}年${Number(month.slice(5))}月` : "");
  const weeks = ["一", "二", "三", "四", "五", "六", "日"];
  const displayDate = (date: string) => date.replaceAll("-", "/");
  const accessibleDate = (date: string) => {
    const [y, m, d] = date.split("-").map(Number);
    return `${y}年${m}月${d}日`;
  };
  function clamp(date: string) {
    return min && date < min ? min : max && date > max ? max : date;
  }
  function position() {
    if (!expanded) return;
    const rect = trigger.getBoundingClientRect();
    const width = Math.min(288, window.innerWidth - 24);
    const height = Math.min(360, window.innerHeight - 24);
    const actualHeight = panel?.getBoundingClientRect().height || height;
    const below = window.innerHeight - rect.bottom - 12;
    const above = rect.top - 12;
    const top = below >= actualHeight ? rect.bottom + 6
      : above >= actualHeight ? rect.top - actualHeight - 6
      : Math.max(12, Math.min(rect.bottom + 6, window.innerHeight - actualHeight - 12));
    placement = { left: Math.max(12, Math.min(rect.right - width, window.innerWidth - width - 12)), top, width, height };
  }
  function close(restoreFocus = false) {
    panel?.hidePopover();
    expanded = false;
    if (restoreFocus) trigger.focus({ preventScroll: true });
  }
  async function focusDay(date: string) {
    active = clamp(date);
    month = active.slice(0, 7);
    await tick();
    panel?.querySelector<HTMLButtonElement>(`[data-date="${active}"]`)?.focus({ preventScroll: true });
    position();
  }
  async function open() {
    active = clamp(value || today);
    month = active.slice(0, 7);
    expanded = true;
    await tick();
    position();
    await tick();
    if (!expanded) return;
    panel?.showPopover();
    await focusDay(active);
  }
  function choose(date: string) {
    if (!dateAllowed(date, min, max)) return;
    value = date;
    onchange?.(date);
    close(true);
  }
  function canChangeMonth(amount: number) {
    if (!month) return false;
    const target = shiftMonth(`${month}-01`, amount).slice(0, 7);
    return (!min || target >= min.slice(0, 7)) && (!max || target <= max.slice(0, 7));
  }
  async function changeMonth(amount: number) {
    if (!canChangeMonth(amount)) return;
    active = clamp(shiftMonth(active, amount));
    month = active.slice(0, 7);
    await tick();
    position();
  }
  function keydown(event: KeyboardEvent) {
    if (!expanded) {
      if (event.target === trigger && ["ArrowDown", "ArrowUp"].includes(event.key)) {
        event.preventDefault(); void open();
      }
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault(); event.stopPropagation(); close(true); return;
    }
    if (!(event.target instanceof HTMLElement) || !event.target.dataset.date) return;
    const delta: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 };
    let next: string | undefined;
    if (event.key in delta) next = offsetDate(active, delta[event.key]);
    else if (event.key === "PageUp" || event.key === "PageDown") next = shiftMonth(active, event.key === "PageUp" ? -1 : 1);
    else if (event.key === "Home" || event.key === "End") {
      const weekday = (new Date(`${active}T00:00:00Z`).getUTCDay() + 6) % 7;
      next = offsetDate(active, event.key === "Home" ? -weekday : 6 - weekday);
    }
    if (next) { event.preventDefault(); void focusDay(next); }
  }
  onMount(() => {
    const dialog = field.closest("dialog");
    const outside = (event: Event) => {
      if (expanded && event.target instanceof Node && !field.contains(event.target)) close();
    };
    const focusOutside = (event: FocusEvent) => {
      // 点击内部按钮时，焦点可能回落到 dialog/body；父容器获焦不代表离开日历。
      if (event.target instanceof Node && !event.target.contains(field)) outside(event);
    };
    const keyboard = (event: KeyboardEvent) => {
      if (event.target instanceof Node && field.contains(event.target)) keydown(event);
    };
    const dialogClosed = () => close();
    const scroll = (event: Event) => { if (!(event.target instanceof Node) || !panel?.contains(event.target)) position(); };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("focusin", focusOutside);
    document.addEventListener("keydown", keyboard);
    document.addEventListener("scroll", scroll, true);
    window.addEventListener("resize", position);
    dialog?.addEventListener("close", dialogClosed);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("focusin", focusOutside);
      document.removeEventListener("keydown", keyboard);
      document.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", position);
      dialog?.removeEventListener("close", dialogClosed);
    };
  });
</script>

<div class="date-field" bind:this={field}>
  <label for={id}>{label}</label>
  <button {id} bind:this={trigger} class="trigger" type="button" aria-label={`${label}，${accessibleDate(value)}`} aria-haspopup="dialog" aria-expanded={expanded} aria-controls={`${id}-calendar`} onclick={() => expanded ? close() : open()}>
    <span>{displayDate(value)}</span><Icon name="calendar" size={17}/>
  </button>
  {#if expanded}
    <div id={`${id}-calendar`} bind:this={panel} class="calendar" popover="manual" role="dialog" aria-label={`选择${label}`}
      style:left={`${placement.left}px`} style:top={`${placement.top}px`} style:width={`${placement.width}px`} style:max-height={`${placement.height}px`}>
      <div class="calendar-header">
        <button class="previous" type="button" aria-label="上个月" disabled={!canChangeMonth(-1)} onclick={() => changeMonth(-1)}><Icon name="chevron" size={16}/></button>
        <strong aria-live="polite">{monthLabel}</strong>
        <button type="button" aria-label="下个月" disabled={!canChangeMonth(1)} onclick={() => changeMonth(1)}><Icon name="chevron" size={16}/></button>
      </div>
      <table aria-label={monthLabel}>
        <thead><tr>{#each weeks as weekday}<th scope="col">{weekday}</th>{/each}</tr></thead>
        <tbody>{#each [0, 1, 2, 3, 4, 5] as week}<tr>
          {#each days.slice(week * 7, week * 7 + 7) as date}
            <td><button class="day" type="button" data-date={date} class:other-month={date.slice(0, 7) !== month} class:today={date === today}
              aria-label={accessibleDate(date)} aria-pressed={date === value} aria-current={date === today ? "date" : undefined}
              disabled={!dateAllowed(date, min, max)} tabindex={date === active ? 0 : -1}
              onfocus={() => active = date} onclick={() => choose(date)}>{Number(date.slice(8))}</button></td>
          {/each}
        </tr>{/each}</tbody>
      </table>
      <div class="calendar-footer"><span>选择日期后自动收起</span><button type="button" disabled={!dateAllowed(today, min, max)} onclick={() => choose(today)}>今天</button></div>
    </div>
  {/if}
</div>

<style>
  .date-field { display: flex; align-items: center; justify-content: space-between; gap: 16px; margin: 20px 0; }
  label { color: var(--fg-muted); font-size: 13px; }
  button { font: inherit; color: var(--fg); border: 1px solid transparent; border-radius: 6px; background: transparent; }
  button:hover:not(:disabled) { background: var(--hover); }
  button:disabled { opacity: .35; cursor: default; }
  button:focus-visible { outline: 2px solid var(--dash-primary, var(--accent)); outline-offset: 1px; }
  .trigger { display: flex; align-items: center; justify-content: space-between; gap: 16px; min-height: 38px; width: 180px; max-width: 70%; padding: 8px 12px; border-color: var(--line); background: var(--dash-panel, var(--bg)); font-size: 13px; font-variant-numeric: tabular-nums; }
  .trigger[aria-expanded="true"], .trigger:focus-visible { border-color: var(--dash-primary, var(--accent)); outline: none; }
  .calendar { position: fixed; inset: auto; margin: 0; display: none; padding: 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--dash-panel, var(--bg)); color: var(--fg); box-shadow: 0 8px 28px #0002; overflow: auto; overscroll-behavior: contain; }
  .calendar:popover-open { display: block; }
  .calendar-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 10px; }
  .calendar-header strong { font-size: 14px; font-weight: 650; }
  .calendar-header button { display: grid; place-items: center; width: 30px; height: 30px; padding: 0; }
  .previous { transform: rotate(180deg); }
  table { width: 100%; border-collapse: separate; border-spacing: 2px; table-layout: fixed; }
  th { font-size: 11px; font-weight: 500; color: var(--fg-muted); padding: 0 0 6px; text-align: center; }
  td { padding: 0; text-align: center; }
  .day { width: 100%; height: 30px; padding: 0; font-size: 12px; font-variant-numeric: tabular-nums; }
  .other-month { color: var(--fg-muted); }
  .today { color: var(--dash-primary, var(--accent)); border-color: var(--line); font-weight: 650; }
  .day[aria-pressed="true"] { background: var(--accent-button); color: var(--accent-on-button); border-color: transparent; font-weight: 650; }
  .day[aria-pressed="true"]:hover { background: var(--accent-button); }
  .calendar-footer { display: flex; align-items: center; justify-content: space-between; gap: 8px; border-top: 1px solid var(--line); margin-top: 10px; padding-top: 10px; }
  .calendar-footer span { color: var(--fg-muted); font-size: 10px; }
  .calendar-footer button { color: var(--dash-primary, var(--accent)); padding: 4px 8px; font-size: 12px; }
</style>
