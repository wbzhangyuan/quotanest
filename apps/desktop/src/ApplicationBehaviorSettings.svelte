<script lang="ts">
  import { onMount } from "svelte";
  import type { NotchPreferences } from "$protocol/NotchPreferences";
  import type { NotchSnapshot } from "$protocol/NotchSnapshot";
  import { notchStatus, setApplicationBehavior } from "./ipc";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import { applicationOptions } from "./lib/settings-catalog";

  let { options, saving, onsave }: { options: NotchPreferences; saving: boolean;
    onsave: (command: () => Promise<DesktopSettings>) => Promise<void> } = $props();
  const groups = [
    { title: "启动设置", help: "控制登录和启动时的行为。", keys: ["launchAtLogin", "showWindowOnLaunch"] },
    { title: "窗口设置", help: "设置窗口置顶与 Dock 图标。", keys: ["windowAlwaysOnTop", "showDockIcon"] },
  ];
  let status = $state<NotchSnapshot | null>(null);
  let loading = $state(true);
  let error = $state("");
  let disposed = false;
  async function refresh() {
    try { const next = await notchStatus(); if (!disposed) { status = next; error = ""; } }
    catch (cause) { if (!disposed) error = `无法读取应用状态：${String(cause)}`; }
    finally { if (!disposed) loading = false; }
  }
  onMount(() => { void refresh(); return () => { disposed = true; }; });
  function checked(key: keyof NotchPreferences): boolean {
    if (key === "launchAtLogin") return status?.launchAtLogin ?? options[key];
    // 未设置时沿用按窗口显示的行为，不表示已开启常驻。
    return options[key] ?? false;
  }
  async function toggle(key: keyof NotchPreferences) {
    await onsave(() => setApplicationBehavior(key, !checked(key)));
    if (key === "launchAtLogin") await refresh();
  }
</script>

{#each groups as group}
<section class="settings-section" aria-label={group.title} aria-busy={saving || loading}>
  <div class="settings-meta"><h2>{group.title}</h2><p>{group.help}</p></div>
  <div class="settings-controls">
  <div class="settings-table">
    {#each applicationOptions.filter(item => group.keys.includes(item.key)) as item}
      <div class="settings-row" data-setting={`notch-${item.key}`}>
        <div><span id={`application-${item.key}`}>{item.label}</span><p id={`application-help-${item.key}`}>{item.help}</p></div>
        <button class="switch" type="button" role="switch" aria-labelledby={`application-${item.key}`}
          aria-describedby={`application-help-${item.key}`}
          aria-checked={checked(item.key)} disabled={saving || loading || !status?.platformSupported}
          onclick={() => void toggle(item.key)}><span></span></button>
      </div>
    {/each}
  </div>
  </div>
</section>
{/each}
  {#if loading}<p class="settings-note" role="status">正在读取应用状态…</p>{/if}
  {#if status && !status.platformSupported}<p class="settings-note">这些应用行为设置当前仅支持 macOS。</p>{/if}
  {#if status?.loginRequiresApproval}<p class="settings-note">登录启动等待系统批准，请在系统设置 → 通用 → 登录项与扩展中允许 QuotaNest。</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p><button class="settings-button" disabled={saving || loading} onclick={() => void refresh()}>重新检查</button>{/if}

<style>
  .error { color: var(--danger); overflow-wrap: anywhere; }
</style>
