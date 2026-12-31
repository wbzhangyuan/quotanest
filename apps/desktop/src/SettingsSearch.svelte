<script lang="ts">
  import { onMount, tick } from "svelte";
  import Icon from "./Icon.svelte";
  import { searchSettings, type SettingEntry } from "./lib/settings-catalog";
  import { settingsSearchEntries } from "./lib/settings-plugins";
  import type { PluginInfo } from "./lib/plugins";
  let { onselect, plugins }: { onselect: (entry: SettingEntry) => void; plugins: PluginInfo[] } = $props();
  let field: HTMLDivElement;
  let input: HTMLInputElement;
  let query = $state("");
  let expanded = $state(false);
  let active = $state(0);
  let shortcut = $state("Ctrl K");
  const catalog = $derived(settingsSearchEntries(plugins));
  const matches = $derived(searchSettings(query, catalog));
  $effect(() => {
    if (active >= matches.length) active = Math.max(0, matches.length - 1);
  });
  async function choose(entry: SettingEntry) {
    expanded = false;
    query = "";
    onselect(entry);
  }
  async function keydown(event: KeyboardEvent) {
    if (event.key === "Escape") { event.preventDefault(); expanded = false; return; }
    if (event.key === "Enter" && expanded) {
      event.preventDefault();
      if (matches[active]) void choose(matches[active]);
      return;
    }
    if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key) || !matches.length) return;
    // Home / End 只在打开的结果列表中选项，未打开时保留输入框的原生行为。
    if (!expanded && (event.key === "Home" || event.key === "End")) return;
    event.preventDefault();
    if (!expanded) { expanded = true; active = event.key === "ArrowUp" ? matches.length - 1 : 0; }
    else active = event.key === "Home" ? 0 : event.key === "End" ? matches.length - 1 : Math.max(0, Math.min(matches.length - 1, active + (event.key === "ArrowDown" ? 1 : -1)));
    await tick();
    document.getElementById(`settings-result-${active}`)?.scrollIntoView({ block: "nearest" });
  }
  onMount(() => {
    shortcut = /Mac/.test(navigator.platform) ? "⌘ K" : "Ctrl K";
    const keyboard = (event: KeyboardEvent) => {
      if ((event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === "k" && !document.querySelector("dialog[open]")) {
        event.preventDefault(); input.focus(); input.select(); expanded = true;
      }
    };
    const outside = (event: Event) => { if (event.target instanceof Node && !field.contains(event.target)) expanded = false; };
    window.addEventListener("keydown", keyboard);
    document.addEventListener("pointerdown", outside);
    document.addEventListener("focusin", outside);
    return () => {
      window.removeEventListener("keydown", keyboard);
      document.removeEventListener("pointerdown", outside);
      document.removeEventListener("focusin", outside);
    };
  });
</script>

<div class="settings-search" bind:this={field}>
  <div class="search-input">
    <Icon name="search" size={14} />
    <input bind:this={input} type="search" role="combobox" aria-label="搜索全部设置" placeholder="搜索设置项或插件…"
      aria-autocomplete="list" aria-expanded={expanded} aria-controls={expanded ? "settings-search-results" : undefined}
      aria-activedescendant={expanded && matches.length ? `settings-result-${active}` : undefined}
      bind:value={query} onfocus={() => { expanded = true; active = 0; }} oninput={() => { expanded = true; active = 0; }} onkeydown={keydown} />
    <kbd aria-hidden="true">{shortcut}</kbd>
  </div>
  {#if expanded}
    <div class="results-panel">
      <div id="settings-search-results" role="listbox" aria-label="设置搜索结果">
        {#each matches as entry, index (entry.id)}
          <button id={`settings-result-${index}`} type="button" role="option" tabindex="-1" aria-selected={active === index}
            onpointermove={() => { active = index; }} onclick={() => { void choose(entry); }}>
            <span>{entry.label}</span><small>{entry.category}</small>
          </button>
        {/each}
      </div>
      {#if !matches.length}<p role="status">未找到匹配的设置</p>{/if}
    </div>
  {/if}
</div>

<style>
  .settings-search { position: relative; min-width: 0; }
  .search-input { display: flex; align-items: center; gap: 7px; height: 30px; padding: 0 9px; border: 1px solid var(--rim); border-radius: 6px; background: var(--surface); color: var(--fg-muted); }
  .search-input:focus-within { outline: 2px solid var(--accent); outline-offset: 1px; }
  input { flex: 1; min-width: 0; width: 100%; border: 0; padding: 0; outline: 0; background: transparent; color: var(--fg); font: inherit; font-size: 12px; user-select: text; -webkit-user-select: text; }
  input::placeholder { color: var(--fg-dim); }
  kbd { flex: none; border: 1px solid var(--line); border-radius: 4px; padding: 0 5px; background: var(--bg); font-family: inherit; font-size: 10px; white-space: nowrap; }
  .results-panel { position: absolute; z-index: 5; top: calc(100% + 6px); right: 0; width: max(100%, 310px); max-width: calc(100vw - 100px); padding: 5px; border: 1px solid var(--rim); border-radius: 8px; background: var(--surface); box-shadow: 0 8px 24px rgb(0 0 0 / 15%); }
  [role="listbox"] { max-height: min(360px, calc(100vh - 100px)); overflow: auto; overscroll-behavior: contain; }
  button { display: flex; align-items: center; justify-content: space-between; gap: 12px; width: 100%; padding: 10px; border: 0; border-radius: 5px; text-align: left; background: transparent; color: var(--fg); font-size: 13px; }
  button[aria-selected="true"] { background: var(--hover); }
  small { flex: none; color: var(--fg-dim); font-size: 11px; }
  p { margin: 0; padding: 18px 8px; text-align: center; color: var(--fg-dim); font-size: 12px; }
  @media (max-width: 650px) { kbd { display: none; } .results-panel { width: 100%; max-width: none; } }
</style>
