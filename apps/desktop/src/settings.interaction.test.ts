import { mount, tick, unmount } from "svelte";
import { writable } from "svelte/store";
import { expect, it, vi } from "vitest";
import Settings from "./Settings.svelte";
import type { PluginInfo } from "./lib/plugins";
import { moveColumn, shownColumns } from "./lib/menu-order";
import type { MenuPreview } from "./ipc";

const plugins = writable<{ plugins: PluginInfo[]; loading: boolean; error: string }>({ plugins: [], loading: false, error: "" });
const initial = [0, 1, 3, 9, 2, 4, 5, 6, 10, 7];
let order = [...initial];
const snapshot = () => ({ preferences: { timeZone: null, notch: {}, menuBarItemSpacing: 12, menuBarSummary: true,
  menuBarItems: {}, menuBarOrder: order, messagePushEnabled: false, messagePushIntervalMinutes: 5,
  notifications: { nativeEnabled: true, mutedPlugins: [] } }, menuBarSupported: true });
const preview = (): MenuPreview => ({ order, mask: 273, values: Array(11).fill("—"), levels: 0 });
vi.mock("./lib/plugins", () => ({
  createPluginFeed: () => plugins,
  pluginAssets: () => new Promise(() => {}),
}));
vi.mock("./ipc", () => ({
  desktopSettings: async () => snapshot(), onDesktopSettings: async () => () => {},
  notchStatus: async () => ({}), pendingSettingsPage: async () => null, onSettingsNavigate: async () => () => {},
  notificationStatus: async () => ({ enabled: false, defaultIntervalMinutes: 5, nativeEnabled: true, platformSupported: true, access: "authorized", mutedPlugins: [], channels: [], recent: [], error: null }),
  onNotificationStatus: async () => () => {},
  sendTestNotification: async () => ({ delivered: true, suppressed: false, reason: null }),
  setMessagePush: async () => snapshot(),
  setMessagePushInterval: async () => snapshot(),
  setNotificationPreferences: async () => snapshot(),
  menuBarPreview: async () => preview(),
  setMenuBarOrder: async (ids: number[]) => { order = ids; return snapshot(); },
}));
const extension = { manifest: { id: "sample", name: "测试插件", version: "1.0.0",
  contributions: [{ slot: "settings", id: "config", title: "自定义设置" }] }, enabled: true, digest: "test" } as PluginInfo;

it("设置窗口随安装、启停和卸载更新，删除当前功能时回到管理页，重新打开保留顺序", async () => {
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  HTMLElement.prototype.scrollTo = vi.fn();
  HTMLElement.prototype.scrollIntoView = vi.fn();
  const rail = (name: string) => document.querySelector<HTMLButtonElement>('nav button[aria-label="' + name + '"]');
  const change = async (items: PluginInfo[]) => { plugins.set({ plugins: items, loading: false, error: "" }); await tick(); };
  const open = async () => {
    const view = mount(Settings, { target: document.body });
    await vi.waitFor(() => expect(document.querySelector(".time-section")).toBeTruthy());
    return view;
  };
  const goMenu = async () => {
    rail("任务栏")!.click();
    await vi.waitFor(() => expect(document.querySelectorAll("[data-column]")).toHaveLength(3));
  };
  let view = await open();
  try {
    expect(document.querySelector('nav [aria-label="功能设置"]')).toBeNull();
    expect(rail("预警与通知")).toBeTruthy();
    rail("预警与通知")!.click();
    await vi.waitFor(() => expect(document.querySelector('[data-setting="notifications-enabled"]')).toBeTruthy());
    rail("通用")!.click();
    await tick();
    const search = document.querySelector<HTMLInputElement>('[aria-label="搜索全部设置"]')!;
    search.value = "自定义设置";
    search.dispatchEvent(new Event("input", { bubbles: true }));
    await tick();
    expect(document.querySelector('#settings-search-results [role="option"]')).toBeNull();
    await change([extension]);
    expect(document.querySelector('#settings-search-results [role="option"]')?.textContent).toContain("自定义设置");
    search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await tick();
    expect(document.querySelector('[data-preference-tab="config"]')).toBeTruthy();
    await change([{ ...extension, enabled: false }]);
    expect(rail("测试插件")).toBeNull();
    expect(document.querySelector("main h1")?.textContent).toBe("插件管理");
    await change([extension]);
    rail("测试插件")!.click();
    await tick();
    await change([]);
    expect(document.querySelector("main h1")?.textContent).toBe("插件管理");
    await goMenu();
    const cpu = document.querySelector<HTMLButtonElement>('[data-column="4"]')!;
    cpu.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    await vi.waitFor(() => expect(shownColumns(preview())).toEqual([4, 0, 7]));
    expect(order).toEqual([4, 1, 3, 9, 2, 0, 5, 6, 10, 7]);
    await unmount(view);
    view = await open();
    await goMenu();
    expect(document.querySelector("[data-column]")?.textContent).toContain("CPU");
    const speed = document.querySelector<HTMLButtonElement>('[data-column="7"]')!;
    speed.setPointerCapture = vi.fn();
    document.elementFromPoint = () => document.querySelector('[data-column="4"]');
    for (const type of ["pointerdown", "pointermove", "pointerup"]) {
      speed.dispatchEvent(new PointerEvent(type, { pointerId: 1, isPrimary: true, button: 0, bubbles: true }));
      await tick();
    }
    await vi.waitFor(() => expect(shownColumns(preview())).toEqual([7, 4, 0]));
    expect(order).toEqual([7, 1, 3, 9, 2, 4, 5, 6, 10, 0]);
  } finally { await unmount(view); vi.unstubAllGlobals(); }
});

it("仅下载时仍显示网速列，双向只占一席，过期拖动不改动隐藏列", () => {
  const data = { ...preview(), order: initial };
  expect(shownColumns(data)).toEqual([0, 4, 7]);
  expect(shownColumns({ ...data, mask: 384 })).toEqual([7]);
  expect(moveColumn(data, 7, 0)).toEqual([7, 1, 3, 9, 2, 0, 5, 6, 10, 4]);
  expect(moveColumn(data, 9, 0)).toEqual(initial);
});
