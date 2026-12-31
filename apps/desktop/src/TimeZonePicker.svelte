<script lang="ts">
  import { tick } from "svelte";
  import { commonTimeZones, otherTimeZones, effectiveTimeZone } from "./lib/time-zone";
  import Icon from "./Icon.svelte";

  let { value, saving = false, onchange }: {
    value: string | null;
    saving?: boolean;
    onchange: (value: string | null) => void;
  } = $props();
  let trigger: HTMLButtonElement;
  let dialog: HTMLDialogElement;
  let search: HTMLInputElement;
  let query = $state("");
  let active = $state(0);
  const system = $derived({ value: "", label: "跟随系统", detail: effectiveTimeZone(), group: "" });
  const options = $derived([
    system,
    ...commonTimeZones.map(zone => ({ ...zone, detail: zone.value, group: "常用时区" })),
    ...otherTimeZones(value).map(zone => ({ value: zone, label: zone, detail: "", group: "其他地区" })),
  ]);
  const selected = $derived(options.find(option => option.value === (value ?? "")) ?? system);
  const filtered = $derived(options.filter(option =>
    `${option.label} ${option.detail}`.toLowerCase().includes(query.trim().toLowerCase())));

  async function open() {
    if (saving) return;
    query = "";
    active = Math.max(0, options.findIndex(option => option.value === (value ?? "")));
    dialog.showModal();
    await tick();
    search.focus();
    dialog.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }

  function choose(next: string) {
    if (saving) return;
    dialog.close();
    if (next !== (value ?? "")) onchange(next || null);
  }

  async function focusOption(index: number) {
    active = Math.max(0, Math.min(filtered.length - 1, index));
    await tick();
    dialog.querySelectorAll<HTMLButtonElement>('[role="option"]')[active]?.focus();
  }

  function keydown(event: KeyboardEvent) {
    // 搜索框原生 Escape 会先清空文字；统一为一次按键关闭弹层。
    if (event.key === "Escape") {
      event.preventDefault();
      dialog.close();
      return;
    }
    const inSearch = event.target === search;
    const inList = (event.target as HTMLElement).getAttribute("role") === "option";
    if ((inSearch || inList) && filtered.length) {
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        event.preventDefault();
        void focusOption(inSearch ? (event.key === "ArrowDown" ? 0 : filtered.length - 1)
          : active + (event.key === "ArrowDown" ? 1 : -1));
      } else if (inList && (event.key === "Home" || event.key === "End")) {
        event.preventDefault();
        void focusOption(event.key === "Home" ? 0 : filtered.length - 1);
      }
    }
    if (event.key === "Tab") {
      const controls = dialog.querySelectorAll<HTMLElement>('button:not([tabindex="-1"]), input');
      const first = controls[0];
      const last = controls[controls.length - 1];
      // 与账号弹窗一致，在弹层内循环焦点。
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault(); last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault(); first.focus();
      }
    }
  }
</script>

<button bind:this={trigger} id="time-zone" class="trigger" type="button" aria-haspopup="dialog"
  aria-labelledby="time-title time-zone-current" aria-describedby="time-help" aria-busy={saving} aria-disabled={saving} onclick={open}>
  <span class="selection" id="time-zone-current"><span>{selected.label}</span>{#if selected.detail}<small>{selected.detail}</small>{/if}</span>
  <span class="chevron" aria-hidden="true">⌄</span>
</button>

<dialog bind:this={dialog} aria-labelledby="time-zone-title" onclose={() => trigger.focus()} onkeydown={keydown}>
  <header><h2 id="time-zone-title">选择应用时区</h2>
    <button class="close" type="button" aria-label="关闭时区选择" onclick={() => dialog.close()}><Icon name="close" size={18} /></button>
  </header>
  <div class="search">
    <input bind:this={search} type="search" bind:value={query} aria-label="搜索时区" placeholder="搜索地区或时区" oninput={() => active = 0} />
  </div>
  <div class="options" role="listbox" aria-label="应用时区">
    {#each filtered as option, index (option.value)}
      {#if option.group && option.group !== filtered[index - 1]?.group}
        <div class="group" role="presentation">{option.group}</div>
      {/if}
      <button type="button" role="option" aria-selected={option.value === (value ?? "")} tabindex={active === index ? 0 : -1}
        onfocus={() => active = index} onclick={() => choose(option.value)}>
        <span class="option-copy"><span>{option.label}</span>{#if option.detail}<small>{option.detail}</small>{/if}</span>
        <svg class="check" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12 4 4L19 6" /></svg>
      </button>
    {/each}
  </div>
  {#if !filtered.length}<p class="empty" role="status">未找到匹配的时区</p>{/if}
  <footer>选择后自动保存</footer>
</dialog>

<style>
  .trigger { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: min(100%, 320px); min-height: 32px; padding: 6px 9px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); text-align: left; }
  .trigger:hover { background: var(--hover); }
  .trigger[aria-disabled="true"] { opacity: 0.5; cursor: default; }
  .selection { display: flex; align-items: baseline; gap: 8px; flex-wrap: wrap; min-width: 0; overflow-wrap: anywhere; }
  small { color: var(--fg-dim); font-size: 12px; }
  .chevron { color: var(--fg-dim); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  dialog { width: calc(100% - 32px); max-width: 420px; max-height: calc(100% - 32px); margin: auto; padding: 0; border: 1px solid var(--rim); border-radius: 8px; background: var(--surface); color: var(--fg); box-shadow: 0 12px 40px rgb(0 0 0 / 20%); overflow: hidden; }
  dialog[open] { display: flex; flex-direction: column; }
  dialog::backdrop { background: rgb(0 0 0 / 32%); }
  header { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 18px 18px 12px 24px; }
  h2 { margin: 0; font-size: 18px; font-weight: 700; }
  .close { display: grid; place-items: center; flex: 0 0 30px; height: 30px; padding: 0; border: 0; border-radius: 50%; background: transparent; color: var(--fg-dim); }
  .close:hover { background: var(--hover); }
  .search { padding: 0 20px 12px; }
  input { width: 100%; min-width: 0; height: 40px; padding: 0 11px; border: 1px solid var(--line); border-radius: 8px; background: var(--action-bg); color: var(--fg); font: inherit; user-select: text; -webkit-user-select: text; }
  input::placeholder { color: var(--fg-dim); }
  input:focus { outline: 2px solid var(--accent); outline-offset: -1px; }
  .options { min-height: 0; max-height: 380px; overflow-y: auto; overscroll-behavior: contain; padding: 4px 12px 8px; }
  .options button { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; min-height: 44px; padding: 9px 12px; border: 0; border-radius: 8px; background: transparent; text-align: left; }
  .options button:hover { background: var(--hover); }
  .options button[aria-selected="true"] { background: var(--accent-button); color: var(--accent-on-button); }
  .options button[aria-selected="true"] small { color: inherit; }
  .option-copy { display: grid; gap: 2px; min-width: 0; overflow-wrap: anywhere; }
  .check { flex-shrink: 0; visibility: hidden; }
  [aria-selected="true"] .check { visibility: visible; }
  .group { padding: 16px 12px 6px; color: var(--fg-dim); font-size: 12px; font-weight: 600; }
  .empty { padding: 24px; margin: 0; text-align: center; color: var(--fg-dim); }
  footer { padding: 12px 24px; border-top: 1px solid var(--line); color: var(--fg-dim); font-size: 12px; }
</style>
