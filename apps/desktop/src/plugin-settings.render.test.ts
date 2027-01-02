import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import { readable } from "svelte/store";
import usageManifest from "../../../plugins/usage/plugin.json";
import systemManifest from "../../../plugins/system/plugin.json";
import PluginSettings from "./PluginSettings.svelte";
import { searchSettings } from "./lib/settings-catalog";
import { pluginSettingsOrder, settingsNavigation, settingsSearchEntries } from "./lib/settings-plugins";
import type { PluginInfo } from "./lib/plugins";

const usage = { manifest: usageManifest, enabled: true, running: false, error: null, digest: "test-usage" } as PluginInfo;
const system = { manifest: systemManifest, enabled: false, running: false, error: null, digest: "test-system" } as PluginInfo;
const plugins = [usage, system];
const feed = { ...readable({ plugins, loading: false, error: "" }), refresh: async () => {} };
const props = {
  feed, plugins, onselect: () => {}, onopen: () => {},
};

describe("设置插件概览和详情", () => {
  it("读取清单顺序，默认呈现插件卡片和真实状态", () => {
    expect(pluginSettingsOrder(usage)).toBeLessThan(pluginSettingsOrder(system));
    const html = render(PluginSettings, { props }).body;
    expect(html).toContain('class="plugin-cards');
    expect(html).toContain(usageManifest.name);
    expect(html).toContain("已停用");
    expect(html).not.toContain('role="tablist"');
  });

  it("管理详情只提供入口，展示项从对应页面访问且不暴露预警通知入口", () => {
    const html = render(PluginSettings, { props: { ...props, selected: usage } }).body;
    expect(html).toContain('data-plugin-settings="usage"');
    expect(html).toContain("全部插件");
    expect(html).not.toContain('role="tablist"');
    const entries = settingsSearchEntries(plugins);
    for (const [id, page] of [["menu-codex", "menu"], ["popover-claude", "popover"], ["dashboard-codex", "dashboard"], ["rule-4", "feature:usage"], ["agent-sources", "feature:usage"]]) {
      expect(entries.find(item => item.id === id)).toMatchObject({ page, pluginId: "usage" });
    }
    expect(entries.find(item => item.id === "notifications-enabled")).toBeUndefined();
    expect(entries.find(item => item.id === "rule-1")).toBeUndefined();
    expect(html).not.toContain('class="plugin-cards');
  });

  it("基础设置不再包含预警与通知页，旧插件通知贡献点也会被过滤", () => {
    const disabledUsage = { ...usage, enabled: false };
    const legacyAlertUsage = {
      ...usage,
      manifest: {
        ...usage.manifest,
        contributions: [...usage.manifest.contributions, { id: "alerts", slot: "settings", page: "notifications", title: "AI 额度预警规则" }],
      },
    } as PluginInfo;
    const nav = settingsNavigation([disabledUsage, system]);
    expect(nav.pages.find(p => p.id === "notifications")).toBeUndefined();
    const legacyNav = settingsNavigation([legacyAlertUsage]);
    expect(legacyNav.pages.find(p => p.id === "notifications")).toBeUndefined();
    expect(legacyNav.panels.filter(p => p.contribution.id === "alerts" || p.page === "notifications")).toEqual([]);
  });

  it("停用后的插件仍可通过名称找到，设置项过滤掉", () => {
    const entries = settingsSearchEntries(plugins);
    expect(searchSettings(systemManifest.name, entries)[0]).toMatchObject({
      pluginId: "system", target: '[data-plugin-settings="system"]',
    });
    expect(searchSettings("上传速度数据长度", entries)).toEqual([]);
  });
});

it("仅注册展示贡献的插件仍有直达入口，无设置的插件只进入管理", () => {
  const activeSystem = { ...system, enabled: true };
  const empty = { ...usage, manifest: { ...usage.manifest, contributions: [] } };
  const nav = settingsNavigation([activeSystem, empty]);
  expect(nav.pages.filter(p => p.plugin).map(p => [p.label, p.shortcut])).toEqual([["系统监控", "menu"]]);
  expect(settingsSearchEntries([empty]).filter(e => e.pluginId === "usage").map(e => e.page)).toEqual(["plugins"]);
  expect(settingsSearchEntries([{ ...usage, error: "启动失败" }]).filter(e => e.pluginId === "usage").map(e => e.page)).toEqual(["plugins"]);
});
