import type { DashboardItems } from "$protocol/DashboardItems";
import type { MenuBarItems } from "$protocol/MenuBarItems";
import type { MenuBarQuotaPeriods } from "$protocol/MenuBarQuotaPeriods";
import type { SystemMonitorItems } from "$protocol/SystemMonitorItems";
import type { PopoverItems } from "$protocol/PopoverItems";
import type { NotchPreferences } from "$protocol/NotchPreferences";

// 分类、显示项与搜索目录共用名称，避免入口改名后搜索仍显示旧名称。
export const quotaFetchSetting = {
  label: "获取套餐余额",
  help: "关闭后停止查询各厂商的剩余额度，本地 Token 用量统计照常。",
};
export const quotaFetchDisabledMessage = "已关闭获取套餐余额";

const settingsCategories = [
  { id: "general", label: "通用", icon: "settings", description: "设置应用时区、窗口与启动行为。" },
  { id: "account", label: "账号管理", icon: "user", description: "管理登录账号、个人资料与第三方账号绑定。" },
  { id: "menu", label: "任务栏", icon: "menubar", description: "控制任务栏常驻摘要与项目间距。" },
  { id: "sources", label: "AI 来源", icon: "layers", description: "自动检测本机已安装的主流 AI Agent 并管理启用状态。" },
  { id: "popover", label: "弹窗显示", icon: "layers", description: "独立选择点击任务栏图标后弹窗中的显示内容。" },
  { id: "dashboard", label: "主界面显示", icon: "layers", description: "选择在主界面中显示的 AI 工具用量与额度。" },
  { id: "notifications", label: "预警与通知", icon: "bell", description: "管理全局预警通知、本机系统通知通道与各功能插件的预警规则。" },
  { id: "plugins", label: "插件管理", icon: "layers", description: "安装、启用、停用和更新本机功能插件。" },
  { id: "calendar", label: "日历", icon: "calendar", description: "设置星期起始日、列高亮、农历、节日与休息制度。" },
  { id: "notch", label: "隐藏刘海", icon: "computer", description: "让菜单栏回到完整宽度，设置自动隐藏和双击隐藏刘海。" },
  { id: "display", label: "AI 额度预警规则", icon: "bell", description: "按模型和账号设置文字预警、预警通知、预警阈值与推送频率。" },
  { id: "environment", label: "环境检测", icon: "computer", description: "检查采集服务、插件与本机数据来源。" },
  { id: "about", label: "关于", icon: "info", description: "了解 QuotaNest、当前版本与更新记录。" },
] as const;
export const settingsPages = settingsCategories.filter(page => ["general", "account", "menu", "notifications", "plugins", "environment", "about"].includes(page.id));
export type SettingsPage = string;
export const summaryItems: { key: keyof MenuBarItems; label: string; vendor?: keyof MenuBarQuotaPeriods; keywords?: string }[] = [
  { key: "codex", label: "Codex", vendor: "codex" },
  { key: "claude", label: "Claude", vendor: "claude" },
  { key: "claudeFable", label: "Claude Fable" },
  { key: "antigravity", label: "Antigravity", vendor: "antigravity", keywords: "agy" },
  { key: "todayTokens", label: "今日 Token" },
];
export type PopoverToggleKey = Exclude<keyof PopoverItems, "vendors">;
export type DashboardToggleKey = Exclude<keyof DashboardItems, "vendors">;
export const popoverUsageItems: { key: PopoverToggleKey; label: string; help?: string; keywords?: string }[] = [
  { key: "codex", label: "Codex" },
  { key: "claude", label: "Claude", help: "可控制是否包含 Fable 独立周额度", keywords: "Fable 常规额度 独立周额度 关闭" },
  { key: "antigravity", label: "Antigravity" },
  { key: "todayTokens", label: "Token 用量" },
];
export const dashboardToolItems: { key: DashboardToggleKey; label: string; help: string }[] = [
  { key: "codex", label: "Codex", help: "主界面显示 Codex 的额度与 Token 用量" },
  { key: "claude", label: "Claude", help: "主界面显示 Claude Code 的额度与 Token 用量" },
  { key: "antigravity", label: "Antigravity", help: "主界面显示 Antigravity 的额度与 Token 用量" },
];
export const systemItems: { key: keyof SystemMonitorItems; label: string; help: string }[] = [
  { key: "cpu", label: "CPU", help: "处理器使用率" },
  { key: "gpu", label: "GPU", help: "图形处理器使用率" },
  { key: "ram", label: "RAM", help: "内存使用率" },
  { key: "disk", label: "DISK", help: "启动硬盘空间占用率" },
  { key: "upload", label: "上传速度", help: "红色标记 · 每秒发送量" },
  { key: "download", label: "下载速度", help: "蓝色标记 · 每秒接收量" },
];
export const otherPopoverItems: { key: PopoverToggleKey; label: string; help: string }[] = [
  { key: "calendar", label: "日历", help: "月历与 macOS 日程" },
];
export const pluginDisplayItems: { pluginId: string; key: PopoverToggleKey; label: string; help: string }[] = [
  { pluginId: "pomodoro", key: "pomodoro", label: "显示番茄钟", help: "控制弹窗卡片与主界面报表；隐藏后后台继续计时。需要停止功能时，请停用插件。" },
];
export const notchOptions: { key: keyof NotchPreferences; label: string; help: string; group: string }[] = [
  { key: "alwaysHide", label: "始终隐藏刘海", help: "屏幕缩放变化或唤醒后，自动切回无刘海模式。", group: "刘海控制" },
  { key: "doubleClickHide", label: "双击刘海区域隐藏", help: "在屏幕顶部黑色刘海区域双击即可隐藏。", group: "刘海控制" },
];
export const applicationOptions: { key: keyof NotchPreferences; label: string; help: string; group: string }[] = [
  { key: "windowAlwaysOnTop", label: "窗口始终置顶", help: "让主界面和设置窗口保持在其他普通窗口上方。", group: "应用行为" },
  { key: "showMenuBarIcon", label: "显示菜单栏图标", help: "显示菜单栏图标及已开启的额度和系统摘要。", group: "应用行为" },
  { key: "showDockIcon", label: "显示 Dock 图标", help: "开启后始终显示；关闭后仅在主界面或设置窗口打开、最小化时显示。", group: "应用行为" },
  { key: "launchAtLogin", label: "登录时启动", help: "登录 Mac 后自动运行应用，由系统管理登录项。", group: "应用行为" },
  { key: "showWindowOnLaunch", label: "启动时显示窗口", help: "应用启动后打开主界面；关闭后仅在后台运行。", group: "应用行为" },
];
export type SettingEntry = { id: string; label: string; page: SettingsPage; category: string; target: string; keywords: string; pluginId?: string; fallback?: string };
function entry(page: SettingsPage, id: string, label: string, target: string, keywords = ""): SettingEntry {
  const category = settingsCategories.find(item => item.id === page)!.label;
  const pluginId = page === "calendar" || id === "popover-calendar" ? "calendar"
    : page === "notch" ? "notch"
    : id.startsWith("system-") || id.startsWith("network-length-") ? "system"
    : id === "quota-fetch" || id === "rule-4" || id === "sources" || page === "sources" || page === "popover" || page === "dashboard" || page === "display" || id.startsWith("menu-") || id.startsWith("period-") ? "usage"
    : id === "plugin-display-pomodoro" ? "pomodoro" : undefined;
  if (!pluginId) return { id, label, page, category, target, keywords };
  const names: Record<string, string> = { calendar: "日历", notch: "隐藏刘海", system: "系统监控", usage: "AI 额度与用量", pomodoro: "番茄钟" };
  const scope = `[data-plugin-settings="${pluginId}"]`;
  const tab = { sources: "sources", popover: "display", dashboard: "dashboard-display", display: "alerts" }[id];
  const fallback = id.startsWith("rule-") ? `${scope} .rules-page`
    : id === "calendar-big-week" ? `${scope} [data-setting="calendar-schedule"]` : scope;
  return { id, label, page: "plugins", pluginId, category: `插件管理 · ${names[pluginId]}`,
    target: tab ? `${scope} [data-preference-tab="${tab}"]` : target === "main header" ? scope : `${scope} ${target}`,
    fallback, keywords: `${category} ${keywords}` };
}
export const settingEntries: SettingEntry[] = [
  ...settingsCategories.map(page => entry(page.id, page.id, page.label, "main header")),
  entry("environment", "diagnose", "检测采集环境", '[data-setting="diagnose"]', "诊断 ChatGPT 端口 命令 日志 权限 排查"),
  entry("general", "time", "应用时区", ".time-section", "软件时区设置 地区 时间"),
  entry("notifications", "notifications-enabled", "启用预警通知", '[data-setting="notifications-enabled"]', "全局 推送 提醒 开关"),
  entry("notifications", "notifications-interval", "默认推送冷却", '[data-setting="notifications-interval"]', "间隔 分钟 防打扰"),
  entry("notifications", "notifications-native", "本机系统通知", '[data-setting="notifications-native"]', "横幅 权限 macOS Windows"),
  entry("notifications", "notifications-test", "发送测试通知", '[data-setting="notifications-test"]', "测试 横幅 验证"),
  entry("account", "login", "登录账号", '[data-setting="login"]', "注册账号"),
  entry("account", "profile", "个人资料", '[data-setting="profile"]'),
  entry("account", "avatar", "账号头像", '[data-setting="avatar"]'),
  entry("account", "name", "账号名称", '[data-setting="name"]'),
  entry("account", "email", "登录邮箱", '[data-setting="email"]'),
  entry("account", "save-profile", "保存资料", '[data-setting="profile-actions"]'),
  entry("account", "cancel-profile", "取消修改", '[data-setting="profile-actions"]'),
  entry("account", "binding", "第三方账号", ".bindings", "绑定"),
  entry("account", "huawei", "华为账号", ".bindings", "绑定"),
  entry("account", "sessions", "登录管理", ".sessions"),
  entry("account", "switch-account", "切换账号", ".sessions"),
  entry("account", "logout", "退出登录", ".sessions"),
  entry("menu", "summary", "任务栏显示", ".summary-row", "菜单栏 常驻摘要"),
  entry("plugins", "quota-fetch", quotaFetchSetting.label, '[data-setting="quota-fetch"]', "额度 采集 剩余 Token"),
  entry("sources", "agent-sources", "自动检测与启用来源", '[data-setting="agent-sources"]', "Pi OpenCode Gemini Copilot Cursor Kimi DeepSeek GLM Cline Roo Goose Kiro Amp Droid Qwen Windsurf Agent"),
  entry("menu", "spacing", "项目间距", ".spacing-section", "间隔"),
  ...summaryItems.map(item => entry("menu", `menu-${item.key}`, item.label, `[data-setting="menu-${item.key}"]`, item.keywords)),
  ...summaryItems.filter(item => item.vendor).map(item => entry("menu", `period-${item.key}`, `${item.label} 额度周期`, `[data-setting="menu-${item.key}"]`, "5小时 整周")),
  ...systemItems.map(item => entry("menu", `system-${item.key}`, item.label, `[data-setting="system-${item.key}"]`, item.help)),
  ...(["upload", "download"] as const).map(direction => entry("menu", `network-length-${direction}`, `${direction === "upload" ? "上传" : "下载"}速度数据长度`, `[data-setting="network-length-${direction}"]`, "网速 数字 字符 小数点 自动宽度 3–8")),
  ...popoverUsageItems.map(item => entry("popover", `popover-${item.key}`, item.label, `[data-setting="popover-${item.key}"]`, `${item.help ?? ""} ${item.keywords ?? ""}`.trim())),
  ...dashboardToolItems.map(item => entry("dashboard", `dashboard-${item.key}`, item.label, `[data-setting="dashboard-${item.key}"]`, item.help)),
  ...otherPopoverItems.map(item => entry("plugins", `popover-${item.key}`, `显示${item.label}`, `[data-setting="plugin-display-${item.key}"]`, `弹窗 ${item.help}`)),
  ...pluginDisplayItems.map(item => entry("plugins", `plugin-display-${item.key}`, item.label, `[data-setting="plugin-display-${item.key}"]`, item.help)),
  entry("notch", "notch-hidden", "隐藏 MacBook 刘海", '[data-setting="notch-hidden"]', "Say No to Notch 屏幕 菜单栏"),
  ...[
    ["week-start", "每周开始于", "起始日 星期"], ["highlight", "高亮星期列", "周一 周二 周三 周四 周五 周六 周日"],
    ["showLunar", "显示农历", "阴历 闰月"], ["showFestivals", "显示节日", "春节 母亲节 父亲节 青年节"],
    ["showWorkdays", "显示工作日", "班 休"], ["showOfficialHolidays", "显示法定调休", "法定 放假 调休 补班 节假日"], ["schedule", "休息制度", "单休 双休 大小周 自定义 上班 休息日 作息"], ["big-week", "大周参考日期", "大小周 双休 轮换"],
  ].map(([key, label, keywords]) => entry("calendar", `calendar-${key}`, label, `[data-setting="calendar-${key}"]`, keywords)),
  ...notchOptions.map(item => entry("notch", `notch-${item.key}`, item.label, `[data-setting="notch-${item.key}"]`, item.help)),
  ...applicationOptions.map(item => entry("general", `notch-${item.key}`, item.label, `[data-setting="notch-${item.key}"]`, item.help)),
  ...["文字预警变色", "预警通知", "预警阈值", "推送频率"].map((label, index) => entry("display", `rule-${index}`, label, `[data-setting="rule-${index}"]`, index === 1 ? "消息推送 提醒" : "")),
  entry("plugins", "rule-4", "获取频率", '[data-setting="rule-4"]', "额度读取 更新 秒 套餐余额"),
  entry("about", "version", "当前版本", '[aria-label="当前版本"]'),
  entry("about", "introduction", "软件简介", '[aria-labelledby="about-introduction"]'),
  entry("about", "name-origin", "名称由来", '[aria-labelledby="about-introduction"]'),
  entry("about", "open-source", "开源致谢", '[aria-labelledby="about-open-source"]', "GitHub 参考项目 开源项目 agent-hud-open cc-switch Stats TrafficMonitor"),
  entry("about", "updates", "更新日志", '[aria-labelledby="about-updates"]'),
];
function normalize(value: string): string { return value.normalize("NFKC").toLowerCase().trim(); }
export function searchSettings(query: string, entries = settingEntries): SettingEntry[] {
  const terms = normalize(query).split(/\s+/).filter(Boolean);
  if (!terms.length) return entries;
  const phrase = terms.join(" ");
  const score = (item: SettingEntry) => normalize(item.label) === phrase ? 0 : normalize(item.label).startsWith(phrase) ? 1 : 2;
  return entries.filter(item => terms.every(term => normalize(`${item.label} ${item.category} ${item.keywords}`).includes(term)))
    .sort((a, b) => score(a) - score(b));
}
