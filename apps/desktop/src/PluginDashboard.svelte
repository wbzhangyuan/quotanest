<script lang="ts">
  import { openSettings } from "./ipc";
  import { createPluginFeed, createPluginSettingsFeed, pluginContributions } from "./lib/plugins";
  import { popoverItems } from "./lib/popover-display";
  import PluginSlots from "./PluginSlots.svelte";
  const feed = createPluginFeed();
  const settingsFeed = createPluginSettingsFeed();
  const timeZone = $derived($settingsFeed.settings?.preferences.timeZone ?? null);
  const display = $derived($settingsFeed.settings ? popoverItems($settingsFeed.settings.preferences) : null);
  const workspaces = $derived(pluginContributions($feed.plugins, "dashboard", { page: "workspace", display }).filter(({ plugin }) => !plugin.error));
  const reports = $derived(pluginContributions($feed.plugins, "dashboard", { page: null, display }));
</script>
{#if $feed.loading || ($settingsFeed.loading && !$settingsFeed.settings)}<p role="status">正在读取工作区…</p>
{:else if $settingsFeed.error}<main class="fallback"><h1>插件工作区</h1><p role="alert">{$settingsFeed.error}</p><button disabled={$settingsFeed.loading} onclick={() => void settingsFeed.refresh()}>重新读取显示偏好</button></main>
{:else if workspaces.length}<PluginSlots slot="dashboard" page="workspace" {timeZone} />
{:else}<main class="fallback">
  <header><h1>插件工作区</h1><button onclick={() => void openSettings()}>打开设置</button></header>
  {#if $feed.error}<p role="alert">插件列表读取失败：{$feed.error}<button onclick={() => void feed.refresh()}>重新读取插件</button></p>{/if}
  <PluginSlots slot="dashboard" page={null} {timeZone}/>
  {#if !$feed.error && !$settingsFeed.loading && !$settingsFeed.error && reports.length === 0}<p>暂无可显示的插件报表，可在设置中启用插件或调整显示选项。</p>{/if}
</main>{/if}
<style>
  .fallback { height: 100vh; overflow-y: auto; padding: 24px; color: var(--fg); }
  header { display: flex; align-items: center; justify-content: space-between; gap: 16px; flex-wrap: wrap; }
  h1 { margin: 0; font-size: 24px; } p { color: var(--fg-dim); }
  [role="alert"] { color: var(--danger); }
  button { border: 1px solid var(--line); border-radius: 7px; padding: 8px 12px; background: var(--surface); color: var(--fg); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
</style>
