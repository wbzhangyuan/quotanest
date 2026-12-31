<script lang="ts">
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { PopoverItems } from "$protocol/PopoverItems";
  import PluginSlot from "./PluginSlot.svelte";
  import { preferenceDescription, type SettingsPanel } from "./lib/settings-plugins";
  import { pluginDisplayItems } from "./lib/settings-catalog";
  import { popoverItems } from "./lib/popover-display";

  let { panels, page, settings, saving, onToggleDisplay, trackSave, manage }: {
    panels: SettingsPanel[]; page: string; settings: DesktopSettings; saving: boolean;
    onToggleDisplay: (key: keyof PopoverItems) => void;
    trackSave: <T>(command: () => Promise<T>) => Promise<T>;
    manage: (id?: string) => void;
  } = $props();
  const visible = $derived(panels.filter(p => p.page === page && !p.plugin.error));
  const toggles = $derived(pluginDisplayItems.filter(item => page === "popover" &&
    panels.some(p => p.plugin.manifest.id === item.pluginId && !p.plugin.error)));
  const selectedMetrics = $derived(new Map(Object.entries({
    ...settings.preferences.menuBarItems,
    ...settings.preferences.menuBarSystemItems,
  })));
  const display = $derived(popoverItems(settings.preferences));
</script>

<div class:menu-groups={page === "menu"} class:notification-groups={page === "notifications"}>
  {#each visible as { plugin, contribution } (plugin.manifest.id + ":" + contribution.id)}
    {@const section = preferenceDescription(plugin, contribution)}
    <section class="plugin-section" class:settings-section={page !== "menu" && page !== "notifications" && !!section}
      data-plugin-settings={plugin.manifest.id} aria-label={section?.title ?? contribution.title}>
      {#if page === "menu"}
        {@const metrics = plugin.manifest.contributions.filter(c => c.slot === "menubar" && c.metric)}
        <h2>{plugin.manifest.name}
          {#if metrics.length}
            <small>已选 {metrics.filter(item => selectedMetrics.get(item.metric!)).length} 项</small>
          {/if}
        </h2>
      {:else if page === "notifications"}
        <div class="notification-plugin-heading">
          <h2>{section?.title ?? contribution.title}</h2>
          <p>{section?.description ?? contribution.description ?? `来自「${plugin.manifest.name}」插件的预警规则。`}</p>
        </div>
      {:else if section}
        <div class="settings-meta"><h2>{section.title}</h2><p>{section.description}</p></div>
      {:else if visible.length > 1}
        <h2>{contribution.title}</h2>
      {/if}
      <div class="settings-controls" data-preference-tab={contribution.id}>
        <PluginSlot {plugin} {contribution} timeZone={settings.preferences.timeZone} {trackSave} />
      </div>
    </section>
  {/each}
  {#each toggles as item (item.key)}
    <section class="settings-section" data-plugin-settings={item.pluginId}>
      <div class="settings-meta"><h2>{item.label}</h2><p id={"plugin-display-help-" + item.key}>{item.help}</p></div>
      <div class="settings-controls settings-table">
        <div class="settings-row" data-setting={"plugin-display-" + item.key}>
          <span id={"plugin-display-label-" + item.key}>{item.label}</span>
          <button class="switch" type="button" role="switch" disabled={saving}
            aria-checked={display[item.key]} aria-labelledby={"plugin-display-label-" + item.key}
            aria-describedby={"plugin-display-help-" + item.key} onclick={() => onToggleDisplay(item.key)}><span></span></button>
        </div>
      </div>
    </section>
  {/each}
</div>
{#if !visible.length && !toggles.length}
  <p class="settings-note">{page === "notifications" ? "暂无已启用插件提供预警规则。启用支持预警的插件后，其规则将自动显示在此处。" : "暂无可用的设置项。请检查是否已启用提供此功能的插件。"}</p>
  <button class="settings-button" onclick={() => manage()}>前往插件管理</button>
{/if}

<style>
  .menu-groups { display: grid; grid-template-columns: repeat(2, minmax(0,1fr)); gap: 24px; }
  .notification-groups { display: grid; gap: 18px; }
  .notification-plugin-heading { margin: 4px 0 12px; }
  .notification-plugin-heading h2 { margin: 0; font-size: 15px; font-weight: 650; }
  .notification-plugin-heading p { margin: 4px 0 0; color: var(--fg-muted); font-size: 12px; }
  section { min-width: 0; }
  section:only-child { grid-column: 1 / -1; }
  section > h2 small { color: var(--fg-muted); font-weight: 400; font-size: 12px; }
  section > h2 { display: flex; align-items: center; justify-content: space-between; margin: 6px 0 14px; font-size: 16px; }
  @container settings-pane (max-width: 790px) {
    .menu-groups { grid-template-columns: minmax(0,1fr); }
  }
</style>
