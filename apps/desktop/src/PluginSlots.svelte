<script lang="ts">
  import PluginSlot from "./PluginSlot.svelte";
  import { openSettings } from "./ipc";
  import { popoverItems } from "./lib/popover-display";
  import { createPluginFeed, createPluginSettingsFeed, pluginContributions, type MountSlotFilter, type Slot } from "./lib/plugins";
  let { slot, timeZone = null, hiddenIds = [], excludeIds = [], page, filter, onReady }: {
    slot: Slot; timeZone?: string | null; hiddenIds?: string[]; excludeIds?: string[]; page?: string | null; filter?: MountSlotFilter; onReady?: () => void;
  } = $props();
  const feed = createPluginFeed();
  const settingsFeed = createPluginSettingsFeed();
  const display = $derived($settingsFeed.settings ? popoverItems($settingsFeed.settings.preferences) : null);
  const entries = $derived(pluginContributions($feed.plugins, slot, { page, hiddenIds, excludeIds, display, filter }));
</script>
{#if $feed.error}<p class="error" role="alert">插件列表读取失败：{$feed.error}<button type="button" onclick={() => void feed.refresh()}>重新读取</button></p>{/if}
{#if $settingsFeed.error}<p class="error" role="alert">{$settingsFeed.error}<button type="button" disabled={$settingsFeed.loading} onclick={() => void settingsFeed.refresh()}>重新读取显示偏好</button></p>{/if}
{#each entries as {plugin, contribution} (plugin.manifest.id + plugin.digest + contribution.id)}
    {#if plugin.error}<p class="error" role="alert">{plugin.manifest.name}：{plugin.error}。可在插件管理中重试。</p>
    {:else}<PluginSlot {plugin} {contribution} {timeZone} {onReady} ancestorIds={excludeIds} />{/if}
{/each}
{#if page === "workspace" && !$feed.loading && entries.length === 0}<p class="error">尚未启用主界面插件。<button onclick={() => void openSettings()}>打开设置</button></p>{/if}
<style>.error { color: var(--danger); font-size: 12px; } button { color: var(--fg); background: var(--surface); border: 1px solid var(--line); border-radius: 6px; padding: 6px 10px; cursor: pointer; }</style>
