<script lang="ts">
  import { onMount, tick } from "svelte";
  let { id, label, value, options, disabled = false, compact = false, onchange }: {
    id: string;
    label: string;
    value: string | null;
    options: { value: string | null; label: string }[];
    disabled?: boolean;
    compact?: boolean;
    onchange: (value: string | null) => void;
  } = $props();
  let trigger: HTMLButtonElement;
  let field: HTMLDivElement;
  let panel = $state<HTMLDivElement>();
  let expanded = $state(false);
  let placement = $state<{ left: number; top: number | null; bottom: number | null; width: number; height: number }>({ left: 0, top: 0, bottom: null, width: 0, height: 280 });
  let search = $state<HTMLInputElement>();
  let query = $state("");
  let active = $state(0);
  const searchable = $derived(options.length > 6);
  const selected = $derived(options.find(option => option.value === value));
  const filtered = $derived(options.filter(option => option.label.toLowerCase().includes(query.trim().toLowerCase())));

  function position() {
    if (!expanded) return;
    const rect = trigger.getBoundingClientRect();
    const below = window.innerHeight - rect.bottom - 12;
    const above = rect.top - 12;
    const upward = below < 120 && above > below;
    const height = Math.min(280, Math.max(60, upward ? above : below));
    const width = Math.min(Math.max(rect.width, 180), window.innerWidth - 24);
    placement = { left: Math.max(12, Math.min(rect.left, window.innerWidth - width - 12)), top: upward ? null : rect.bottom + 4, bottom: upward ? window.innerHeight - rect.top + 4 : null, width, height };
  }
  function close(restoreFocus = false) {
    panel?.hidePopover();
    expanded = false;
    if (restoreFocus) trigger.focus();
  }
  async function open() {
    if (disabled) return;
    query = "";
    active = Math.max(0, options.findIndex(option => option.value === value));
    expanded = true;
    position();
    await tick();
    if (!expanded) return;
    // 自定义浮层进入顶层，避免被滚动容器裁切，也能显示在模态框内。
    panel?.showPopover();
    if (searchable) search?.focus({ preventScroll: true });
    else panel?.querySelectorAll<HTMLButtonElement>('[role="option"]')[active]?.focus({ preventScroll: true });
    panel?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
    position();
  }
  onMount(() => {
    const dialog = field.closest("dialog");
    const dialogClosed = () => close();
    const outside = (event: Event) => {
      if (expanded && event.target instanceof Node && !field.contains(event.target)) close();
    };
    const keyboard = (event: KeyboardEvent) => {
      if (event.target instanceof Node && field.contains(event.target)) keydown(event);
    };
    const scroll = (event: Event) => {
      if (!(event.target instanceof Node) || !panel?.contains(event.target)) position();
    };
    document.addEventListener("pointerdown", outside);
    document.addEventListener("focusin", outside);
    document.addEventListener("keydown", keyboard);
    document.addEventListener("scroll", scroll, true);
    window.addEventListener("resize", position);
    dialog?.addEventListener("close", dialogClosed);
    return () => {
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("focusin", outside);
      document.removeEventListener("keydown", keyboard);
      document.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", position);
      dialog?.removeEventListener("close", dialogClosed);
    };
  });
  $effect(() => { if (disabled) expanded = false; });
  function choose(next: string | null) {
    if (disabled) return;
    onchange(next);
    close(true);
  }
  async function focusOption(index: number) {
    active = Math.max(0, Math.min(filtered.length - 1, index));
    await tick();
    panel?.querySelectorAll<HTMLButtonElement>('[role="option"]')[active]?.focus();
  }
  function keydown(event: KeyboardEvent) {
    if (!expanded) {
      if (event.target === trigger && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
        event.preventDefault(); void open();
      }
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault(); event.stopPropagation(); close(true); return;
    }
    const inSearch = searchable && event.target === search;
    const inList = (event.target as HTMLElement).getAttribute("role") === "option";
    if (inSearch && event.key === "Enter") {
      event.preventDefault();
      if (filtered.length) choose(filtered[0].value);
      return;
    }
    if ((inSearch || inList) && filtered.length) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        void focusOption(inSearch ? (event.key === "ArrowDown" ? 0 : filtered.length - 1) : active + (event.key === "ArrowDown" ? 1 : -1));
      } else if (inList && (event.key === "Home" || event.key === "End")) {
        event.preventDefault(); void focusOption(event.key === "Home" ? 0 : filtered.length - 1);
      }
    }
  }
</script>

<div class="field" class:compact bind:this={field}>
  <label for={id}>{label}</label>
  <button bind:this={trigger} {id} class="trigger" type="button" {disabled} aria-haspopup="listbox" aria-expanded={expanded} aria-controls={`${id}-options`} onclick={() => expanded ? close() : open()}>
    <span>{selected?.label ?? "请选择"}</span>
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
  </button>
  {#if expanded}
  <div bind:this={panel} class="dropdown" popover="manual" style:left={`${placement.left}px`} style:top={placement.top === null ? "auto" : `${placement.top}px`} style:bottom={placement.bottom === null ? "auto" : `${placement.bottom}px`} style:width={`${placement.width}px`} style:max-height={`${placement.height}px`}>
    {#if searchable}
      <div class="search"><input bind:this={search} type="search" bind:value={query} aria-label={`搜索${label}`} placeholder="搜索选项" oninput={() => active = 0} /></div>
    {/if}
    <div id={`${id}-options`} class="options" role="listbox" aria-label={label}>
      {#each filtered as option, index (option.value)}
        <button type="button" role="option" aria-selected={option.value === value} tabindex={active === index ? 0 : -1}
          onfocus={() => active = index} onclick={() => choose(option.value)}>
          <span>{option.label}</span>
          <svg class="check" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12 4 4L19 6" /></svg>
        </button>
      {/each}
    </div>
    {#if !filtered.length}<p class="empty" role="status">未找到匹配的选项</p>{/if}
  </div>
  {/if}
</div>

<style>
  .field { display: grid; gap: 8px; min-width: 0; }
  label { font-size: 13px; font-weight: 600; }
  .compact { gap: 0; }
  .compact label { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  .compact .trigger { height: var(--choice-height, 38px); min-height: var(--choice-height, 38px); padding: 0 10px; gap: 8px; border-radius: 6px; font-weight: 400; background: var(--choice-bg, var(--action-bg)); }
  .compact .trigger span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .compact .trigger svg { width: 14px; height: 14px; }
  button { font: inherit; color: var(--fg); }
  .trigger { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; min-height: 42px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--action-bg); text-align: left; font-size: 13px; font-weight: 600; }
  .trigger span, .options button span { min-width: 0; overflow-wrap: anywhere; }
  .trigger svg { flex-shrink: 0; color: var(--fg-dim); }
  .trigger:hover:not(:disabled) { background: var(--hover); }
  .trigger:disabled { opacity: 0.5; cursor: default; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .trigger[aria-expanded="true"] { border-color: var(--accent); }
  .trigger[aria-expanded="true"] svg { transform: rotate(180deg); }
  .dropdown { position: fixed; inset: auto; margin: 0; z-index: 10; display: none; flex-direction: column; box-sizing: border-box; padding: 4px; border: 1px solid var(--rim); border-radius: 10px; background: var(--choice-panel, var(--bg)); color: var(--fg); box-shadow: 0 6px 20px rgb(0 0 0 / 16%); overflow: hidden; }
  .dropdown:popover-open { display: flex; }
  .search { flex-shrink: 0; padding: 4px 4px 8px; }
  input { box-sizing: border-box; width: 100%; height: 40px; padding: 0 11px; border: 1px solid var(--line); border-radius: 8px; background: var(--action-bg); color: var(--fg); font: inherit; user-select: text; -webkit-user-select: text; }
  input:focus { outline: 2px solid var(--accent); outline-offset: -1px; }
  .options { min-height: 0; max-height: 240px; overflow-y: auto; overscroll-behavior: contain; padding: 2px; }
  .options button { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; min-height: 40px; padding: 10px 12px; border: 0; border-radius: 8px; background: transparent; text-align: left; font-size: 13px; }
  .options button:hover { background: var(--hover); }
  .options button[aria-selected="true"] { background: var(--accent-button); color: var(--accent-on-button); }
  .check { flex-shrink: 0; visibility: hidden; }
  [aria-selected="true"] .check { visibility: visible; }
  .empty { padding: 24px; margin: 0; text-align: center; color: var(--fg-dim); }
</style>
