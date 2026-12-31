import { expect, it } from "vitest";
import { safeReport } from "./plugin-capabilities";
import { createHostClient } from "../../../../packages/plugin-sdk/src/host";
import type { PluginContext } from "../../../../packages/plugin-sdk/src";

it("展示事件去除会话正文和内部字段，并保留额度与聚合桶", () => {
  const value = { report: { schemaVersion: "1.0.0", generatedAt: "now", accounts: [], quotas: [], usage: [], notices: {}, sessions: [{ path: "/private" }], turns: [{ content: "private" }], internal: "private" }, currentQuotas: {}, menuBarQuotaOptions: {}, credential: "private" };
  expect(safeReport(value)).toEqual({ report: { schemaVersion: "1.0.0", generatedAt: "now", accounts: [], quotas: [], usage: [], notices: {}, sessions: [], turns: [] }, currentQuotas: {}, menuBarQuotaOptions: {} });
  expect(safeReport(null)).toBeNull();
});

it("公共客户端只使用具名能力，保留分方向网速和日历授权参数", async () => {
  const calls: unknown[] = [];
  const context: PluginContext = { pluginId: "test", contribution: { id: "test", slot: "settings", title: "test" }, timeZone: null,
    command: async () => { throw Error("不应转发到后台"); }, listen: async () => () => {},
    capability: async <T>(method: string, params: unknown) => { calls.push([method, params]); return null as T; },
  };
  const client = createHostClient(context);
  await client.setMenuBarNetworkLength("upload", 5);
  await client.calendarEvents(1, 2, false);
  await client.setDashboardItems({ codex: true, claude: false, antigravity: true, vendors: {} });
  await client.setDisabledAgents(["pi"]);
  expect(calls).toEqual([
    ["system.network-length", { direction: "upload", length: 5 }],
    ["calendar.events", { start: 1, end: 2, requestAccess: false }],
    ["usage.dashboard", { items: { codex: true, claude: false, antigravity: true, vendors: {} } }],
    ["usage.sources", { disabledAgents: ["pi"] }],
  ]);
  await expect(createHostClient({ ...context, capability: undefined }).desktopSettings()).rejects.toThrow("API 1.1");
});

import { beforeEach, vi } from "vitest";
import { get } from "svelte/store";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createPluginSettingsFeed, pluginAncestors, pluginContributions } from "./plugins";
import type { DesktopSettings } from "$protocol/DesktopSettings";
import type { PluginInfo } from "../../../../packages/plugin-sdk/src";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const display = { codex: true, claude: true, claudeFable: true, antigravity: true, todayTokens: true, calendar: true, pomodoro: true, vendors: {} };
const settings = { preferences: { popoverItems: display, timeZone: "Asia/Taipei" } } as DesktopSettings;
const info = (id: string, page?: string): PluginInfo => ({
  manifest: { id, name: id, version: "1.0.0", apiVersion: "^1.0.0", dataVersion: 1, platforms: [], ui: "ui.js", css: null, backend: null, permissions: [], dependencies: {}, files: {}, contributions: [{ id: "report", slot: "dashboard", title: id, page }] },
  enabled: true, running: false, error: null, digest: id,
});
beforeEach(() => { vi.mocked(invoke).mockReset(); vi.mocked(listen).mockReset(); });

it("用量工作区停用后仍能选择独立报表，全部停用时返回空列表；支持按插件与贡献点过滤", () => {
  const usage = { ...info("usage", "workspace"), enabled: false };
  const pomodoro = info("pomodoro");
  const skillUsage: PluginInfo = {
    ...info("skill-usage"),
    manifest: {
      ...info("skill-usage").manifest,
      contributions: [{ id: "dashboard", slot: "dashboard", title: "Skill 使用率", icon: "layers", order: 60 }],
    },
  };
  expect(pluginContributions([usage, pomodoro, skillUsage], "dashboard", { page: "workspace", display })).toEqual([]);
  const all = pluginContributions([usage, pomodoro, skillUsage], "dashboard", { page: null, display });
  expect(all.map(entry => entry.plugin.manifest.id)).toEqual(["pomodoro", "skill-usage"]);
  expect(all[0].contribution.icon).toBe("clock");
  expect(pluginContributions([usage, pomodoro, skillUsage], "dashboard", {
    page: null, display, filter: { pluginId: "skill-usage", contributionId: "dashboard" },
  }).map(entry => entry.plugin.manifest.id)).toEqual(["skill-usage"]);
  expect(pluginContributions([usage, { ...pomodoro, enabled: false }], "dashboard", { page: null, display })).toEqual([]);
  expect(pluginContributions([pomodoro], "dashboard", { page: null, display: { ...display, pomodoro: false } })).toEqual([]);
});

it("嵌套插槽累计祖先，A 到 B 后不能重新挂载 A 或 B", () => {
  const plugins = [info("a"), info("b"), info("c")];
  const afterA = pluginAncestors([], "a");
  const afterB = pluginAncestors(afterA, "b");
  expect(pluginContributions(plugins, "dashboard", { page: null, excludeIds: afterB }).map(entry => entry.plugin.manifest.id)).toEqual(["c"]);
  expect(pluginAncestors(afterB, "a")).toEqual(["a", "b"]);
});

it("显示偏好读取失败可见且可以重试，重试不重复订阅", async () => {
  const off = vi.fn();
  vi.mocked(listen).mockResolvedValue(off);
  vi.mocked(invoke).mockRejectedValueOnce(Error("disk unavailable")).mockResolvedValue(settings);
  const feed = createPluginSettingsFeed();
  const stop = feed.subscribe(() => {});
  await vi.waitFor(() => expect(get(feed).error).toContain("disk unavailable"));
  expect(get(feed).settings).toBeNull();
  await feed.refresh();
  expect(get(feed)).toEqual({ settings, loading: false, error: "" });
  expect(listen).toHaveBeenCalledTimes(1);
  stop();
  expect(off).toHaveBeenCalledTimes(1);
});

it("偏好事件先到时，晚到旧快照不能覆盖当前显示与时区", async () => {
  let accept!: (event: { payload: DesktopSettings }) => void;
  let resolve!: (value: DesktopSettings) => void;
  vi.mocked(listen).mockImplementation(async (_name, handler) => { accept = handler as typeof accept; return () => {}; });
  vi.mocked(invoke).mockImplementation(() => new Promise(done => { resolve = done as typeof resolve; }));
  const feed = createPluginSettingsFeed(); const stop = feed.subscribe(() => {});
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
  accept({ payload: settings });
  resolve({ ...settings, preferences: { ...settings.preferences, timeZone: "UTC" } });
  await vi.waitFor(() => expect(get(feed).loading).toBe(false));
  expect(get(feed).settings?.preferences.timeZone).toBe("Asia/Taipei");
  stop();
});

it("订阅失败允许重试补订阅，卸载前未完成的订阅会在返回后清理", async () => {
  let finish!: (stop: () => void) => void;
  const off = vi.fn();
  vi.mocked(invoke).mockResolvedValue(settings);
  vi.mocked(listen).mockRejectedValueOnce(Error("listen failed")).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  const feed = createPluginSettingsFeed(); const stop = feed.subscribe(() => {});
  await vi.waitFor(() => expect(get(feed).error).toContain("listen failed"));
  const pending = feed.refresh();
  stop(); finish(off); await pending;
  expect(off).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledTimes(1);
});
