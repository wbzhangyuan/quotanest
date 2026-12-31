<script lang="ts">
  import { mount, unmount, untrack } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import { invoke } from "@tauri-apps/api/core";
  import { getCurrentWindow } from "@tauri-apps/api/window";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import { version as appVersion } from "../src-tauri/tauri.conf.json";
  import PluginSlots from "./PluginSlots.svelte";
  import { popoverItems } from "./lib/popover-display";
  import { safeReport } from "./lib/plugin-capabilities";
  import { pluginAncestors, pluginAssets, pluginCall, pluginContributions, pluginList, onPluginEvent, type PluginInfo, type Contribution, type PluginContext, type PluginModule } from "./lib/plugins";
  let { plugin, contribution, timeZone = null, onReady, ancestorIds = [], trackSave }: {
    plugin: PluginInfo; contribution: Contribution; timeZone?: string | null; onReady?: () => void;
    ancestorIds?: string[]; trackSave?: <T>(command: () => Promise<T>) => Promise<T>;
  } = $props();
  // 这些现有能力写入桌面偏好；设置窗口只观察结果，授权与写入仍由宿主处理。
  const preferenceWrites = new Set([
    "usage.quota-fetch", "usage.rules", "usage.menu", "usage.period", "usage.dashboard", "display.items",
    "system.menu", "system.network-length", "calendar.settings", "notch.settings",
  ]);
  let target: HTMLDivElement; let loading = $state(true); let error = $state(""); let retry = $state(0);
  const pluginDigest = $derived(plugin.digest);
  const contributionId = $derived(contribution.id);
  $effect(() => {
    pluginDigest; contributionId; timeZone; retry; ancestorIds;
    return untrack(mountPlugin);
  });
  // 贡献点列表随显示偏好重算，已挂载的界面应保留自身状态。
  function mountPlugin() {
    if (!target) return;
    let disposed = false; let cleanup: (() => void | Promise<void>) | undefined; let url = ""; let style: HTMLStyleElement | undefined;
    const off: (() => void)[] = [];
    function track(stop: () => void) {
      let stopped = false;
      const once = () => { if (!stopped) { stopped = true; stop(); } };
      if (disposed) once(); else off.push(once);
      return once;
    }
    loading = true; error = "";
    const context: PluginContext = {
      pluginId: plugin.manifest.id, contribution, timeZone, appVersion,
      capability: <T>(method: string, params: unknown = null) => {
        if (disposed) return Promise.reject(new Error("插件界面已卸载"));
        const request = () => invoke<T>("plugin_capability", { id: plugin.manifest.id, method, params });
        return trackSave && preferenceWrites.has(method) ? trackSave(request) : request();
      },
      subscribe: async <T>(event: string, handler: (payload: T) => void) => {
        await invoke("plugin_authorize_event", { id: plugin.manifest.id, event });
        const stop = event === "focus"
          ? await getCurrentWindow().onFocusChanged(e => { if (!disposed && e.payload) handler(undefined as T); })
          : await listen<T>(event === "refresh" ? "plugins-refresh" : event, e => { if (!disposed) handler(event === "report" ? safeReport(e.payload) as T : e.payload); });
        return track(stop);
      },
      listSlot: async (slot) => {
        if (disposed) return [];
        const [plugins, settings] = await Promise.all([
          pluginList(),
          invoke<DesktopSettings>("desktop_settings").catch(() => null),
        ]);
        if (disposed) return [];
        const display = settings ? popoverItems(settings.preferences) : null;
        return pluginContributions(plugins, slot, {
          page: null,
          excludeIds: pluginAncestors(ancestorIds, plugin.manifest.id),
          display,
        }).map(({ plugin: item, contribution: entry }) => ({
          pluginId: item.manifest.id,
          pluginName: item.manifest.name,
          contribution: entry,
        }));
      },
      mountSlot: (element, slot, filter) => {
        if (disposed) return () => {};
        const view = mount(PluginSlots, {
          target: element,
          props: { slot, timeZone, page: null, excludeIds: pluginAncestors(ancestorIds, plugin.manifest.id), filter },
        });
        let stopped = false;
        const stop = () => { if (!stopped) { stopped = true; void unmount(view); } };
        return track(stop);
      },
      command: (method, params) => disposed ? Promise.reject(new Error("插件界面已卸载")) : pluginCall(plugin.manifest.id, method, params),
      listen: async <T>(name: string, handler: (payload: T) => void) => {
        const stop = await onPluginEvent<T>(plugin.manifest.id, name, payload => { if (!disposed) handler(payload); });
        return track(stop);
      },
    };
    const container = document.createElement("div"); target.appendChild(container);
    void (async () => {
      try {
        const assets = await pluginAssets(plugin.manifest.id); if (disposed) return;
        style = document.createElement("style"); style.textContent = assets.css; document.head.appendChild(style);
        url = URL.createObjectURL(new Blob([assets.javascript], { type: "text/javascript" }));
        const module: PluginModule = await import(/* @vite-ignore */ url);
        if (disposed) return;
        if (typeof module.mount !== "function") throw new Error("插件缺少界面挂载入口");
        const stop = await module.mount(container, context);
        if (typeof stop !== "function") throw new Error("插件必须提供界面清理函数");
        if (disposed) await stop(); else cleanup = stop;
      } catch (cause) { if (!disposed) error = String(cause); }
      finally { if (!disposed) { loading = false; onReady?.(); } }
    })();
    return () => { disposed = true; off.forEach(stop => stop()); void cleanup?.(); style?.remove(); if (url) URL.revokeObjectURL(url); container.remove(); };
  }
</script>
<div class="plugin-slot" bind:this={target} aria-busy={loading} data-plugin={plugin.manifest.id} data-contribution={contribution.id}></div>
{#if loading}<p class="status" role="status">正在读取{contribution.title}…</p>{/if}
{#if error}<p class="error" role="alert">{contribution.title}：{error}<button type="button" onclick={() => retry++}>重新加载</button></p>{/if}
<style>
 .plugin-slot { min-width: 0; } .status { color: var(--fg-dim); font-size: 12px; } .error { color: var(--danger); font-size: 12px; } button { border: 1px solid var(--line); border-radius: 6px; background: var(--surface); color: var(--fg); padding: 6px 10px; margin-left: 8px; cursor: pointer; } button:focus-visible { outline: 2px solid var(--accent); }
</style>
