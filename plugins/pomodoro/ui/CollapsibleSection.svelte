<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "./Icon.svelte";
  let { id, title, summary = "", icon = "chart", symbol = "", badge = "", initiallyExpanded = true, trailing, children }:
    { id: string; title: string; summary?: string; icon?: string; symbol?: string; badge?: string; initiallyExpanded?: boolean; trailing?: Snippet; children: Snippet } = $props();
  function restore() {
    try { const value = localStorage.getItem(`quotanest.popover.section.${id}`); return value === null ? initiallyExpanded : value === "true"; }
    catch { return initiallyExpanded; }
  }
  let expanded = $state(restore());
  function toggle() {
    expanded = !expanded;
    try { localStorage.setItem(`quotanest.popover.section.${id}`, String(expanded)); }
    catch { /* 当前窗口仍可折叠。 */ }
  }
</script>

<section aria-label={title} class="collapsible-section" class:collapsed={!expanded}>
  <div class="section-heading">
    <button class="section-toggle" type="button" aria-expanded={expanded} aria-controls={`${id}-body`} onclick={toggle}>
      <span class="section-icon" aria-hidden="true">{#if symbol}{symbol}{:else}<Icon name={icon} size={17}/>{/if}</span><strong>{title}</strong>
    </button>
    {#if badge || (!expanded && summary)}<span class="summary" class:badge={!!badge} class:neutral={!badge}>{!expanded && summary ? summary : badge}</span>{/if}
    {#if expanded && trailing}{@render trailing()}{/if}
    <button class="fold" type="button" aria-label={`${expanded ? "收起" : "展开"}${title}`} aria-expanded={expanded} aria-controls={`${id}-body`} onclick={toggle}><span class="chevron" class:expanded><Icon name="chevron" size={14}/></span></button>
  </div>
  <div id={`${id}-body`} hidden={!expanded}>{@render children()}</div>
</section>

<style>
  section { padding: 12px 13px; border: 1px solid var(--popover-card-line, var(--line)); border-radius: 13px; background: var(--popover-card, var(--surface)); box-shadow: 0 1px 3px var(--popover-shadow, rgb(20 35 70 / 0.04)); }
  section.collapsed { padding: 10.5px 13px; }
  .section-heading { display: flex; align-items: center; justify-content: space-between; gap: 7px; }
  .section-toggle { display: flex; align-items: center; gap: 8px; min-width: 0; flex: 1; border: 0; padding: 1px 0; background: transparent; color: var(--fg); text-align: left; cursor: pointer; }
  strong { font-size: 14px; font-weight: 700; letter-spacing: -0.2px; white-space: nowrap; }
  .section-icon { display: flex; color: var(--accent); font-size: 17px; line-height: 1; }
  .fold { display: grid; place-items: center; border: 0; background: transparent; color: var(--fg-muted); padding: 4px; border-radius: 6px; cursor: pointer; }
  .fold:hover { background: var(--hover); color: var(--fg); }
  .chevron { display: flex; transform: rotate(90deg); transition: transform 120ms ease; }
  .chevron.expanded { transform: rotate(-90deg); }
  .summary { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 11px; font-weight: 600; font-variant-numeric: tabular-nums; max-width: 56%; padding: 2.5px 9px; border-radius: 999px; line-height: 1.3; }
  .badge { color: var(--accent); background: var(--popover-accent-soft, var(--dot-ring)); }
  .neutral { color: var(--popover-pill-neutral-fg, var(--fg-muted)); background: var(--popover-pill-neutral-bg, var(--action-bg)); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 5px; }
  @media (prefers-reduced-motion: reduce) { .chevron { transition: none; } }
</style>
