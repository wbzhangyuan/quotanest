/** API v1：可信插件的界面只能通过宿主提供的 context 使用公共能力。 */
export type Slot = "popover" | "dashboard" | "settings" | "menubar";
export type Contribution = { id: string; slot: Slot; title: string; page?: string; icon?: string; description?: string; order?: number; visibility?: string; metric?: string };
export type Manifest = {
  id: string; name: string; version: string; apiVersion: string; dataVersion: number;
  platforms: string[]; ui: string; css: string | null; backend: string | null;
  permissions: string[]; dependencies: Record<string, string>; contributions: Contribution[];
  files: Record<string, string>;
};
export type PluginInfo = { manifest: Manifest; digest: string; enabled: boolean; running: boolean; error: string | null };
export type SlotEntry = { pluginId: string; pluginName: string; contribution: Contribution };
export type MountSlotFilter = { pluginId: string; contributionId?: string };
export type PluginContext = {
  pluginId: string; contribution: Contribution; timeZone: string | null;
  command<T>(method: string, params?: unknown): Promise<T>;
  listen<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
  /** API 1.1：仅调用声明权限的、具名的宿主能力。 */
  capability?<T>(method: string, params?: unknown): Promise<T>;
  subscribe?<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
  /** API 1.6：查询当前已启用、满足 visibility 偏好且排除祖先/自身的该插槽非 workspace 贡献点（按 order 排序）。 */
  listSlot?(slot: Slot): Promise<SlotEntry[]>;
  mountSlot?(target: HTMLElement, slot: Slot, filter?: MountSlotFilter): () => void | Promise<void>;
  appVersion?: string;
};
export type PluginModule = { mount(target: HTMLElement, context: PluginContext): (() => void | Promise<void>) | Promise<() => void | Promise<void>> };

/** 构建时自带 Svelte；SDK 不导入 Tauri，也不假设宿主前端运行时。 */
export function createClient(context: PluginContext) {
  return {
    command: context.command,
    listen: context.listen,
    settings: {
      get: <T>() => context.command<T>("settings.get"),
      set: <T>(value: T) => context.command<T>("settings.set", value),
    },
  };
}
