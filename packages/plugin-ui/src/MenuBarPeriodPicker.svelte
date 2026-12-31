<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";
  import type { MenuBarQuotaPeriod } from "$protocol/MenuBarQuotaPeriod";

  let { vendor, label, options, preferred, disabled, onchange }: {
    vendor: string; label: string; options: MenuBarQuotaPeriod[];
    preferred: MenuBarQuotaPeriod; disabled: boolean;
    onchange: (period: MenuBarQuotaPeriod) => void;
  } = $props();
  const selected = $derived(options.includes(preferred) ? preferred : options[0]);
  const hint = $derived(options.length === 0 ? "额度信息待获取"
    : options.length === 1 ? (options[0] === "weekly" ? "当前账号仅提供周额度" : "当前账号仅提供 5 小时额度") : "");
  let trigger = $state<HTMLButtonElement>();
  let panel = $state<HTMLDivElement>();
  let expanded = $state(false);
  let placement = $state({ left: 12, top: 12 });
  $effect(() => {
    // 账号或额度状态变化时收起旧说明，避免沿用上一次的展开状态。
    void hint;
    expanded = false;
    if (panel?.matches(":popover-open")) panel.hidePopover();
  });
  function position() {
    if (!trigger || !panel) return;
    const rect = trigger.getBoundingClientRect();
    const width = Math.min(240, window.innerWidth - 24);
    const height = panel.offsetHeight || 48;
    placement = {
      left: Math.max(12, Math.min(rect.right - width, window.innerWidth - width - 12)),
      top: rect.bottom + height + 6 <= window.innerHeight - 12 ? rect.bottom + 6 : Math.max(12, rect.top - height - 6),
    };
  }
  onMount(() => {
    const close = () => { if (panel?.matches(":popover-open")) panel.hidePopover(); };
    document.addEventListener("scroll", close, true);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("scroll", close, true);
      window.removeEventListener("resize", close);
    };
  });
</script>

<div class="period-control">
  <div class="periods segmented-control" role="group" aria-label={`${label} 额度周期`}>
    <button type="button" disabled={disabled || !options.includes("fiveHour")} aria-pressed={selected === "fiveHour"} onclick={() => onchange("fiveHour")}>5 小时</button>
    <button type="button" disabled={disabled || !options.includes("weekly")} aria-pressed={selected === "weekly"} onclick={() => onchange("weekly")}>整周</button>
  </div>
  {#if hint}
    <button bind:this={trigger} class="hint-trigger" type="button" aria-label={`${label} 额度周期说明`} aria-expanded={expanded}
      aria-controls={`period-hint-${vendor}`} popovertarget={`period-hint-${vendor}`} onclick={position}>
      <Icon name="info" size={19} />
    </button>
    <div bind:this={panel} id={`period-hint-${vendor}`} class="hint-panel" popover="auto" role="status"
      style:left={`${placement.left}px`} style:top={`${placement.top}px`}
      ontoggle={(event) => { expanded = event.newState === "open"; if (expanded) position(); }}>{hint}</div>
  {/if}
</div>

<style>
  .period-control { display: flex; align-items: center; gap: 8px; }
  .periods { flex: 0 0 calc(100% - 36px); min-width: 0; }
  .periods button { flex: 1; padding: 7px 8px; font-size: 13px; }
  .hint-trigger { display: flex; align-items: center; justify-content: center; flex: 0 0 28px; width: 28px; height: 28px; padding: 0; border: 0; border-radius: 50%; background: transparent; color: var(--warn); }
  .hint-trigger:hover, .hint-trigger[aria-expanded="true"] { background: var(--hover); }
  .hint-panel { position: fixed; inset: auto; display: none; margin: 0; box-sizing: border-box; width: 240px; max-width: calc(100vw - 24px); padding: 12px; border: 1px solid var(--rim); border-radius: 8px; background: var(--bg); color: var(--fg); box-shadow: 0 4px 16px rgb(0 0 0 / 16%); font-size: 13px; line-height: 1.5; }
  .hint-panel:popover-open { display: block; }
  button:disabled { cursor: default; opacity: 0.5; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
</style>
