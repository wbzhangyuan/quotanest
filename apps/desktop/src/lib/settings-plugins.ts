import type { Contribution, PluginInfo } from "./plugins";
import { settingsPages, settingEntries, type SettingEntry } from "./settings-catalog";

export function pluginSettingsOrder(plugin: PluginInfo): number {
  return plugin.manifest.contributions.find(item => item.slot === "settings")?.order ?? 100;
}

export function pluginStatus(plugin: PluginInfo): string {
  if (plugin.error) return "启动失败";
  if (!plugin.enabled) return "已停用";
  if (!plugin.manifest.backend) return "已启用";
  return plugin.running ? "运行中" : "正在启动";
}

const settingsCopy: Record<string, { title: string; description: string; group?: string }> = {
  "usage/menu": { title: "菜单栏显示内容", description: "选择常驻菜单栏的额度与今日 Token。可选周期取决于当前账号。", group: "菜单栏、弹窗、主界面与额度预警" },
  "usage/display": { title: "弹窗显示项", description: "选择点击托盘图标后显示的内容与来源。" },
  "usage/dashboard-display": { title: "主界面显示", description: "选择主界面显示的来源。隐藏后，后台仍会采集并保留历史。" },
  "usage/quota-fetch": { title: "套餐余额与获取频率", description: "控制是否读取各厂商剩余额度，并按本机账号设置额度获取间隔。" },
  "usage/alerts": { title: "AI 额度预警规则", description: "按本机账号设置文字预警、预警阈值与通知推送规则。" },
  "system/preferences": { title: "系统监控指标", description: "选择每 2 秒更新的指标。上传和下载支持 3–8 字符宽度。", group: "CPU、GPU、内存、硬盘与实时网速" },
  "calendar/display": { title: "日历显示", description: "选择是否在弹窗显示日历。macOS 日程需要系统授权。", group: "农历、节日、法定调休与个人作息" },
  "calendar/preferences": { title: "日历与作息", description: "配置星期起始日、日期标记与个人休息制度。" },
  "notch/preferences": { title: "刘海控制", description: "调整 MacBook 内建屏幕的刘海显示，外接屏不受影响。" },
};

export function preferenceDescription(plugin: PluginInfo, contribution: Contribution) {
  return settingsCopy[plugin.manifest.id + "/" + contribution.id];
}

export function pluginDescription(plugin: PluginInfo): string {
  const settings = plugin.manifest.contributions.filter(item => item.slot === "settings");
  if (plugin.manifest.id === "pomodoro") return "专注与休息计时";
  return settings.map(item => preferenceDescription(plugin, item)?.group).find(Boolean)
    ?? settings.find(item => item.description)?.description
    ?? settings.map(item => item.title).join("、");
}

export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.platform);
export const menuLabel = isMac ? "菜单栏" : "任务栏";
export type SettingsPanel = { plugin: PluginInfo; contribution: Contribution; page: string };
export type NavigationItem = {
  id: string; label: string; icon: string; description: string; group: string;
  plugin?: PluginInfo; shortcut?: string;
};

const features: Record<string, { icon: string; rank: number }> = {
  usage: { icon: "chart", rank: 1 }, system: { icon: "memory", rank: 2 },
  calendar: { icon: "calendar", rank: 3 }, pomodoro: { icon: "clock", rank: 4 },
  notch: { icon: "computer", rank: 5 },
};

// 已发布插件中，日历显示与旧版用量预警使用早期贡献点命名；其余插件按声明归类。
function destination(id: string, c: Contribution) {
  if (id === "calendar" && c.id === "display") return "popover";
  if (id === "usage" && c.id === "alerts") return "notifications";
  if (c.page && ["menu", "popover", "dashboard", "notifications"].includes(c.page)) return c.page;
  return "feature:" + id;
}

export function settingsNavigation(plugins: PluginInfo[]) {
  const panels = plugins.filter(p => p.enabled).flatMap(plugin =>
    plugin.manifest.contributions.filter(c => c.slot === "settings").map(contribution =>
      ({ plugin, contribution, page: destination(plugin.manifest.id, contribution) })))
    .sort((a, b) => (a.contribution.order ?? 50) - (b.contribution.order ?? 50));
  const basic: NavigationItem[] = [
    { ...settingsPages[0], group: "基础设置" },
    { id: "menu", icon: "menubar", label: menuLabel, group: "基础设置", description: "选择显示内容，在「显示顺序」中拖动项目或使用方向键调整位置。" },
    { id: "popover", icon: "message", label: "弹窗", group: "基础设置", description: "选择点击托盘图标后显示的内容。" },
    { id: "dashboard", icon: "overview", label: "主界面", group: "基础设置", description: "选择主界面显示的来源。隐藏来源后仍会保留历史。" },
    { id: "notifications", icon: "bell", label: "预警与通知", group: "基础设置", description: "管理全局预警通知、本机系统通知通道，以及各功能插件的预警规则。" },
  ];
  const functions: NavigationItem[] = [];
  for (const { plugin, contribution, page } of panels) {
    const { id, name } = plugin.manifest;
    const feature = "feature:" + id;
    if (!functions.some(p => p.id === feature) && (page === feature || !panels.some(p => p.plugin === plugin && p.page === feature))) {
      functions.push({ id: feature, label: name, icon: features[id]?.icon ?? contribution.icon ?? "layers", group: "功能设置",
        description: id === "usage" ? "管理本机 AI 来源、采集状态、套餐余额与获取频率。" : pluginDescription(plugin),
        plugin, shortcut: page === feature ? undefined : page });
    }
  }
  const rank = (item: NavigationItem) => features[item.plugin!.manifest.id]?.rank ?? 100;
  functions.sort((a, b) => rank(a) - rank(b));
  const maintenance = settingsPages.filter(p => ["plugins", "environment", "about"].includes(p.id))
    .map(p => ({ ...p, group: "扩展与维护", label: p.id === "about" ? "关于 QuotaNest" : p.label }));
  const pages: NavigationItem[] = [...basic, ...functions, ...maintenance];
  return { pages, panels };
}

function entryContribution(entry: SettingEntry) {
  const { id, pluginId } = entry;
  if (pluginId === "usage") {
    if (/^(menu|period)-/.test(id)) return "menu";
    if (id === "rule-4" || id === "quota-fetch") return "quota-fetch";
    if (id.startsWith("rule-") || id === "display") return "alerts";
    if (id.startsWith("popover")) return "display";
    if (id.startsWith("dashboard")) return "dashboard-display";
    return "sources";
  }
  return id === "popover-calendar" ? "display" : "preferences";
}

export function settingsSearchEntries(plugins: PluginInfo[]): SettingEntry[] {
  const { pages, panels } = settingsNavigation(plugins);
  const entries: SettingEntry[] = [];
  for (const page of pages) {
    const pluginId = page.plugin?.manifest.id;
    if (page.plugin?.error) continue;
    entries.push({ id: page.id, label: page.label, category: page.group, page: page.shortcut ?? page.id, pluginId,
      keywords: page.description, target: page.shortcut ? `[data-plugin-settings="${pluginId}"]` : "main header" });
  }
  entries.push({ id: "order", label: "显示顺序", category: menuLabel, page: "menu", target: '[data-setting="order"]', keywords: "排序 拖动 调整 位置" });
  for (const item of settingEntries) {
    if (pages.some(p => p.id === item.id)) continue;
    if (!item.pluginId) {
      const page = item.id === "notch-showMenuBarIcon" ? "menu" : item.page;
      if (item.id === "notch-showMenuBarIcon" && !isMac) continue;
      entries.push({ ...item, page, category: page === "menu" ? menuLabel : item.category,
        label: item.id === "summary" ? "显示常驻摘要" : item.label, keywords: item.keywords + " " + item.label });
      continue;
    }
    const panel = panels.find(p => p.plugin.manifest.id === item.pluginId && p.contribution.id === entryContribution(item));
    if (!panel || panel.plugin.error) continue;
    const page = item.id === "plugin-display-pomodoro" ? "popover" : panel.page;
    entries.push({ ...item, page, category: pages.find(p => p.id === page)!.label });
  }
  for (const { plugin, contribution, page } of panels) {
    if (plugin.error || contribution.title === plugin.manifest.name) continue;
    const pluginId = plugin.manifest.id;
    if (entries.some(e => e.page === page && e.label === contribution.title)) continue;
    entries.push({ id: "panel:" + pluginId + ":" + contribution.id, label: contribution.title, category: plugin.manifest.name, page, pluginId,
      target: `[data-plugin-settings="${pluginId}"] [data-preference-tab="${contribution.id}"]`, keywords: contribution.description ?? "" });
  }
  for (const { manifest } of plugins) {
    entries.push({ id: "plugin-page-" + manifest.id, label: manifest.name, page: "plugins", category: "插件管理",
      pluginId: manifest.id, target: `[data-plugin-settings="${manifest.id}"]`, keywords: manifest.id + " 安装 启用 停用 卸载" });
  }
  return entries;
}
