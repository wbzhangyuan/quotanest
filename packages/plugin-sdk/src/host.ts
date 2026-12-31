import type { PluginContext } from "./index";
import type { DesktopSettings } from "$protocol/DesktopSettings";
import type { DesktopStatus } from "$protocol/DesktopStatus";
import type { AgentSourceStatus } from "$protocol/AgentSourceStatus";
import type { DesktopReport } from "$protocol/DesktopReport";
import type { UsageReport } from "$protocol/UsageReport";
import type { CalendarSnapshot } from "$protocol/CalendarSnapshot";
import type { CalendarPreferences } from "$protocol/CalendarPreferences";
import type { NotchSnapshot } from "$protocol/NotchSnapshot";
import type { NotchPreferences } from "$protocol/NotchPreferences";
import type { UsageHistoryResponse } from "$protocol/UsageHistoryResponse";
import type { UsageHistogramResponse } from "$protocol/UsageHistogramResponse";
import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
import type { UsageAnnualResponse } from "$protocol/UsageAnnualResponse";
import type { AnnualUsageSummary } from "$protocol/AnnualUsageSummary";
import type { LanPeerInfo } from "$protocol/LanPeerInfo";
import type { LanPeerUpsert } from "$protocol/LanPeerUpsert";
import type { LanPeerProbeResult } from "$protocol/LanPeerProbeResult";
import type { MenuBarItems } from "$protocol/MenuBarItems";
import type { MenuBarQuotaPeriod } from "$protocol/MenuBarQuotaPeriod";
import type { MenuBarQuotaPeriods } from "$protocol/MenuBarQuotaPeriods";
import type { SystemMonitorItems } from "$protocol/SystemMonitorItems";
import type { PopoverItems } from "$protocol/PopoverItems";
import type { DashboardItems } from "$protocol/DashboardItems";
import type { DisplayRule } from "$protocol/DisplayRule";
import type { NotificationAccess } from "$protocol/NotificationAccess";
import type { NotificationChannelInfo } from "$protocol/NotificationChannelInfo";
import type { NotificationDispatchResult } from "$protocol/NotificationDispatchResult";
import type { NotificationRecord } from "$protocol/NotificationRecord";
import type { NotificationRequest } from "$protocol/NotificationRequest";
import type { NotificationSeverity } from "$protocol/NotificationSeverity";
import type { NotificationStatus } from "$protocol/NotificationStatus";

export type {
  AgentSourceStatus,
  DesktopReport,
  DesktopStatus,
  NotificationAccess,
  NotificationChannelInfo,
  NotificationDispatchResult,
  NotificationRecord,
  NotificationRequest,
  NotificationSeverity,
  NotificationStatus,
  UsageAnnualResponse,
  AnnualUsageSummary,
  LanPeerInfo,
  LanPeerUpsert,
  LanPeerProbeResult,
  UsageHistoryResponse,
  UsageReport,
};

/** 本机内存读数；null 表示不可读取，程序已按应用合并并降序取前五。 */
export interface MemorySnapshot {
  ram: number | null;
  swapUsedBytes: number | null;
  programs: { name: string; bytes: number }[] | null;
}

/** 具名公共能力；报告只含额度、账号显示信息和聚合用量，没有会话正文和路径。 */
export function createHostClient(context: PluginContext) {
  function call<T>(method: string, params: unknown = null): Promise<T> {
    if (!context.capability) return Promise.reject(new Error("此插件需要平台 API 1.1"));
    return context.capability<T>(method, params);
  }
  function on<T>(event: string, handler: (payload: T) => void): Promise<() => void> {
    if (!context.subscribe) return Promise.reject(new Error("此插件需要平台 API 1.1"));
    return context.subscribe<T>(event, handler);
  }
  return {
    desktopSettings: () => call<DesktopSettings>("preferences.read"),
    status: () => call<DesktopStatus>("usage.status"),
    reportSnapshot: () => call<DesktopReport | null>("usage.report"),
    usageHistory: (start: string, end: string, knownRevision?: string) => call<UsageHistoryResponse>("usage.history", { start, end, knownRevision }),
    usageHistogram: (boundaries: string[], vendors: string[], knownRevision?: string) => call<UsageHistogramResponse>("usage.histogram", { boundaries, vendors, knownRevision }),
    usageSpeeds: (start: string, end: string) => call<UsageSpeedBucket[]>("usage.speeds", { start, end }),
    usageAnnual: (year: number, timeZone: string | null, vendors?: string[] | null, knownRevision?: string) =>
      call<UsageAnnualResponse>("usage.annual", { year, timeZone, vendors: vendors ?? null, knownRevision }),
    lanPeers: () => call<LanPeerInfo[]>("usage.lan-peers"),
    saveLanPeer: (peer: LanPeerUpsert) => call<LanPeerInfo[]>("usage.lan-peer-save", { peer }),
    removeLanPeer: (id: string) => call<LanPeerInfo[]>("usage.lan-peer-remove", { id }),
    testLanPeer: (id: string, year?: number, timeZone?: string | null) =>
      call<LanPeerProbeResult>("usage.lan-peer-test", { id, year: year ?? null, timeZone: timeZone ?? null }),
    exportUsageCsv: (csv: string) => call<string>("usage.export", { csv }),
    exportUsageImage: (pngBase64: string, year?: number) => call<string>("usage.export-image", { pngBase64, year }),
    refresh: () => call<void>("usage.refresh"),
    setQuotaFetchEnabled: (enabled: boolean) => call<DesktopSettings>("usage.quota-fetch", { enabled }),
    calendarEvents: (start: number, end: number, requestAccess = false) => call<CalendarSnapshot>("calendar.events", { start, end, requestAccess }),
    setCalendarPreferences: (options: CalendarPreferences) => call<DesktopSettings>("calendar.settings", { options }),
    notchStatus: () => call<NotchSnapshot>("notch.status"),
    setNotchSettings: (options: NotchPreferences, hidden?: boolean, loginChange?: boolean) => call<DesktopSettings>("notch.settings", { options, hidden, loginChange }),
    setDisplayRules: (rules: DisplayRule[]) => call<DesktopSettings>("usage.rules", { rules }),
    setMenuBarItems: (items: MenuBarItems) => call<DesktopSettings>("usage.menu", { items }),
    setMenuBarQuotaPeriod: (vendor: keyof MenuBarQuotaPeriods, period: MenuBarQuotaPeriod) => call<DesktopSettings>("usage.period", { vendor, period }),
    setMenuBarSystemItems: (items: SystemMonitorItems) => call<DesktopSettings>("system.menu", { items }),
    memorySnapshot: () => call<MemorySnapshot>("system.memory"),
    setMenuBarNetworkLength: (direction: "upload" | "download", length: number) => call<DesktopSettings>("system.network-length", { direction, length }),
    setPopoverItems: (items: PopoverItems) => call<DesktopSettings>("display.items", { items }),
    setDashboardItems: (items: DashboardItems) => call<DesktopSettings>("usage.dashboard", { items }),
    setDisabledAgents: (disabledAgents: string[]) => call<DesktopSettings>("usage.sources", { disabledAgents }),
    notificationStatus: () => call<NotificationStatus>("notifications.status"),
    sendNotification: (request: NotificationRequest) => call<NotificationDispatchResult>("notifications.send", request),
    openSettings: () => call<void>("window.settings"),
    onDesktopSettings: (handler: (value: DesktopSettings) => void) => on("desktop-settings", handler),
    onNotificationStatus: (handler: (value: NotificationStatus) => void) => on("notifications-status", handler),
    onReport: (handler: (value: DesktopReport) => void) => on("report", handler),
    onStatus: (handler: (value: DesktopStatus) => void) => on("status", handler),
    onWindowFocus: (handler: () => void) => on("focus", handler),
    onRefresh: (handler: () => void) => on("refresh", handler),
    onPluginsChanged: (handler: () => void) => on<void>("plugins-changed", handler),
  };
}
