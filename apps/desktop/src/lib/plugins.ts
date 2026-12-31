import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { writable } from "svelte/store";
import type { DesktopSettings } from "$protocol/DesktopSettings";
import type { PopoverItems } from "$protocol/PopoverItems";
import type { MountSlotFilter, PluginInfo, Slot } from "../../../../packages/plugin-sdk/src";
export type { MountSlotFilter, PluginInfo, Contribution, PluginContext, PluginModule, Slot, SlotEntry } from "../../../../packages/plugin-sdk/src";
export const pluginList = () => invoke<PluginInfo[]>("plugin_list");
export const pluginInspect = (name: string, bytes: number[]) => invoke<PluginInfo["manifest"]>("plugin_inspect", { name, bytes });
export const pluginInstall = (name: string, bytes: number[], trusted: boolean) => invoke<PluginInfo[]>("plugin_install", { name, bytes, trusted });
export const pluginLoadDirectory = (path: string, trusted: boolean) => invoke<PluginInfo[]>("plugin_load_directory", { path, trusted });
export const pluginSetEnabled = (id: string, enabled: boolean) => invoke<PluginInfo[]>("plugin_set_enabled", { id, enabled });
export const pluginUninstall = (id: string) => invoke<PluginInfo[]>("plugin_uninstall", { id });
export const pluginOpenDirectory = (id: string) => invoke<void>("plugin_open_directory", { id });
export const pluginAssets = (id: string) => invoke<{ javascript: string; css: string }>("plugin_assets", { id });
export const pluginCall = <T>(id: string, method: string, params: unknown = null) => invoke<T>("plugin_call", { id, method, params });
export const onPluginEvent = <T>(id: string, name: string, handler: (payload: T) => void) => listen<{ pluginId: string; name: string; payload: T }>("plugin-event", event => {
  if (event.payload.pluginId === id && event.payload.name === name) handler(event.payload.payload);
});

export function createPluginFeed() {
  let refresh = async () => {};
  const store = writable<{ plugins: PluginInfo[]; loading: boolean; error: string }>({ plugins: [], loading: true, error: "" }, set => {
    let disposed = false; let generation = 0; let current: PluginInfo[] = []; const off: (() => void)[] = [];
    refresh = async () => {
      const version = ++generation;
      try { const plugins = await pluginList(); if (!disposed && version === generation) { current = plugins; set({ plugins, loading: false, error: "" }); } }
      catch (cause) { if (!disposed && version === generation) set({ plugins: current, loading: false, error: String(cause) }); }
    };
    void (async () => {
      try { const stop = await listen("plugins-changed", () => void refresh()); if (disposed) stop(); else off.push(stop); }
      catch (cause) { if (!disposed) set({ plugins: current, loading: false, error: String(cause) }); }
      if (!disposed) await refresh();
    })();
    return () => { disposed = true; generation++; off.forEach(fn => fn()); };
  });
  return { subscribe: store.subscribe, refresh: () => refresh() };
}


/** 插槽选择与祖先排除共用同一规则，避免嵌套贡献点重新挂载祖先。 */
export function pluginAncestors(ancestors: readonly string[], id: string): string[] {
  return [...new Set([...ancestors, id])];
}
export function pluginContributions(plugins: PluginInfo[], slot: Slot, options: {
  page?: string | null; hiddenIds?: readonly string[]; excludeIds?: readonly string[]; display?: PopoverItems | null;
  filter?: MountSlotFilter;
} = {}) {
  return plugins.filter(p => p.enabled
    && !options.hiddenIds?.includes(p.manifest.id)
    && !options.excludeIds?.includes(p.manifest.id)
    && (!options.filter || p.manifest.id === options.filter.pluginId))
    .flatMap(plugin => plugin.manifest.contributions.map(c =>
      plugin.manifest.id === "pomodoro" && ["popover", "dashboard"].includes(c.slot)
        ? {
          ...c,
          visibility: c.visibility ?? "pomodoro",
          order: c.order ?? (c.slot === "popover" ? 20 : 50),
          icon: c.icon ?? (c.slot === "dashboard" ? "clock" : undefined),
        } : c
    ).filter(c => c.slot === slot
      && (options.page === undefined || (c.page ?? null) === options.page)
      && (!options.filter?.contributionId || c.id === options.filter.contributionId)
      && (!c.visibility || options.display?.[c.visibility as keyof PopoverItems] === true))
      .map(contribution => ({ plugin, contribution })))
    .sort((a, b) => (a.contribution.order ?? 50) - (b.contribution.order ?? 50));
}

/** 显示偏好读取失败也保留错误和重试入口；事件优先于在途快照。 */
export function createPluginSettingsFeed() {
  let refresh = async () => {};
  const store = writable<{ settings: DesktopSettings | null; loading: boolean; error: string }>({ settings: null, loading: true, error: "" }, set => {
    let disposed = false; let revision = 0; let current: DesktopSettings | null = null;
    let off: (() => void) | undefined; let inFlight = false;
    refresh = async () => {
      if (disposed || inFlight) return;
      inFlight = true;
      set({ settings: current, loading: true, error: "" });
      let subscriptionError = "";
      try {
        if (!off) {
          try {
            const stop = await listen<DesktopSettings>("desktop-settings", event => {
              if (!disposed) { revision++; current = event.payload; set({ settings: current, loading: false, error: "" }); }
            });
            if (disposed) { stop(); return; }
            off = stop;
          } catch (cause) { subscriptionError = `订阅显示偏好失败：${String(cause)}`; }
        }
        if (disposed) return;
        const version = revision;
        try {
          const next = await invoke<DesktopSettings>("desktop_settings");
          if (!disposed && version === revision) current = next;
          if (!disposed) set({ settings: current, loading: false, error: subscriptionError });
        } catch (cause) {
          if (!disposed) set({ settings: current, loading: false, error: version === revision ? `读取显示偏好失败：${String(cause)}` : subscriptionError });
        }
      } finally { inFlight = false; }
    };
    void refresh();
    return () => { disposed = true; revision++; off?.(); };
  });
  return { subscribe: store.subscribe, refresh: () => refresh() };
}
