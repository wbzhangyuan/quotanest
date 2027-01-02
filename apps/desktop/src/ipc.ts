// Rust 侧控制面的薄封装：采集控制、桌面设置、历史查询与事件，外加窗口尺寸工具。
//
// 模型类型一律从 `$protocol`（仓库根的 protocol/ts）引，**前端不手写模型**：
// `UsageReport` / `HudEvent` 由 quotanest-protocol 导出，`DesktopStatus` 由
// quotanest-desktop 的 ts-rs 镜像导出，都落在同一个目录。

import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";

import type { Check } from "$protocol/Check";
import type { DesktopReport } from "$protocol/DesktopReport";
import type { UsageHistogramResponse } from "$protocol/UsageHistogramResponse";
import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
import type { UsageHistoryResponse } from "$protocol/UsageHistoryResponse";
import type { UsageAnnualResponse } from "$protocol/UsageAnnualResponse";
import type { AnnualUsageSummary } from "$protocol/AnnualUsageSummary";
import type { LanPeerInfo } from "$protocol/LanPeerInfo";
import type { LanPeerUpsert } from "$protocol/LanPeerUpsert";
import type { LanPeerProbeResult } from "$protocol/LanPeerProbeResult";
import type { DesktopStatus } from "$protocol/DesktopStatus";
import type { HudEvent } from "$protocol/HudEvent";
import type { UsageReport } from "$protocol/UsageReport";
import type { DesktopSettings } from "$protocol/DesktopSettings";
import type { CalendarPreferences } from "$protocol/CalendarPreferences";
import type { MenuBarItems } from "$protocol/MenuBarItems";
import type { SystemMonitorItems } from "$protocol/SystemMonitorItems";
import type { PopoverItems } from "$protocol/PopoverItems";
import type { DashboardItems } from "$protocol/DashboardItems";
import type { MenuBarQuotaPeriod } from "$protocol/MenuBarQuotaPeriod";
import type { MenuBarQuotaPeriods } from "$protocol/MenuBarQuotaPeriods";
import type { WidgetPreferences } from "$protocol/WidgetPreferences";
import type { DisplayRule } from "$protocol/DisplayRule";
import type { CalendarSnapshot } from "$protocol/CalendarSnapshot";
import type { NotchPreferences } from "$protocol/NotchPreferences";
import type { NotchSnapshot } from "$protocol/NotchSnapshot";
import type { NotificationDispatchResult } from "$protocol/NotificationDispatchResult";
import type { NotificationPreferences } from "$protocol/NotificationPreferences";
import type { NotificationStatus } from "$protocol/NotificationStatus";
import type { PomodoroSnapshot } from "$protocol/PomodoroSnapshot";
import type { PomodoroAction } from "$protocol/PomodoroAction";

export type { DesktopReport, DesktopStatus, HudEvent, UsageReport, UsageHistoryResponse, UsageAnnualResponse, AnnualUsageSummary };

/** 当前窗口的 label。不在 tauri 里（纯 vite 预览）时按 URL hash，再缺省到弹窗。 */
export function windowLabel(): string {
  try {
    return getCurrentWindow().label;
  } catch {
    const hash = window.location.hash.replace(/^#/, "");
    return hash === "" ? "popover" : hash;
  }
}

export const environmentCheck = (): Promise<Check[]> => invoke("environment_check");
export const status = (): Promise<DesktopStatus> => invoke("status");
export const pomodoroSnapshot = (): Promise<PomodoroSnapshot> => invoke("pomodoro_snapshot");
export const pomodoroAction = (action: PomodoroAction): Promise<PomodoroSnapshot> => invoke("pomodoro_action", { action });
export const onPomodoro = (handler: (snapshot: PomodoroSnapshot) => void): Promise<UnlistenFn> => listen<PomodoroSnapshot>("pomodoro", event => handler(event.payload));
export const onPomodoroError = (handler: (error: string) => void): Promise<UnlistenFn> => listen<string>("pomodoro-error", event => handler(event.payload));
export const calendarEvents = (start: number, end: number, requestAccess = false): Promise<CalendarSnapshot> =>
  invoke("calendar_events", { start, end, requestAccess });
export const notchStatus = (): Promise<NotchSnapshot> => invoke("notch_status");
export const setApplicationBehavior = (key: string, enabled: boolean): Promise<DesktopSettings> =>
  invoke("set_application_behavior", { key, enabled });
export const setNotchSettings = (options: NotchPreferences, hidden?: boolean, loginChange?: boolean): Promise<DesktopSettings> =>
  invoke("set_notch_settings", { options, hidden: hidden ?? null, loginChange: loginChange ?? null });
export const reportSnapshot = (): Promise<DesktopReport | null> => invoke("report_snapshot");
export const usageHistory = (start: string, end: string, knownRevision?: string): Promise<UsageHistoryResponse> =>
  invoke("usage_history", { start, end, knownRevision: knownRevision ?? null });
export const usageSpeeds = (start: string, end: string): Promise<UsageSpeedBucket[]> => invoke("usage_speeds", { start, end });
export const usageAnnual = (year: number, timeZone: string | null, vendors?: string[] | null, knownRevision?: string): Promise<UsageAnnualResponse> =>
  invoke("usage_annual", { year, timeZone, vendors: vendors ?? null, knownRevision: knownRevision ?? null });
export const lanPeers = (): Promise<LanPeerInfo[]> => invoke("lan_peers");
export const saveLanPeer = (peer: LanPeerUpsert): Promise<LanPeerInfo[]> => invoke("save_lan_peer", { peer });
export const removeLanPeer = (id: string): Promise<LanPeerInfo[]> => invoke("remove_lan_peer", { id });
export const testLanPeer = (id: string, year?: number, timeZone?: string | null): Promise<LanPeerProbeResult> =>
  invoke("test_lan_peer", { id, year: year ?? null, timeZone: timeZone ?? null });
export const exportUsageCsv = (csv: string): Promise<string> => invoke("export_usage_csv", { csv });
export const exportUsageImage = (pngBase64: string, year?: number): Promise<string> =>
  invoke("export_usage_image", { pngBase64, year: year ?? null });
export const usageHistogram = (boundaries: string[], vendors: string[], knownRevision?: string): Promise<UsageHistogramResponse> =>
  invoke("usage_histogram", { boundaries, vendors, knownRevision: knownRevision ?? null });
export const refresh = (): Promise<void> => invoke("refresh");
export const openMain = (): Promise<void> => invoke("open_main");
export const openSettings = (): Promise<void> => invoke("open_settings");
export const openReferenceRepository = (id: string): Promise<void> => invoke("open_reference_repository", { id });
export const pendingSettingsPage = (): Promise<string | null> => invoke("pending_settings_page");
export const onSettingsNavigate = (handler: (page: string) => void): Promise<UnlistenFn> =>
  listen<string>("settings-navigate", event => handler(event.payload));
export const quit = (): Promise<void> => invoke("quit");
export const desktopSettings = (): Promise<DesktopSettings> => invoke("desktop_settings");
export const setMessagePush = (enabled: boolean): Promise<DesktopSettings> => invoke("set_message_push", { enabled });
export const setMessagePushInterval = (minutes: number): Promise<DesktopSettings> => invoke("set_message_push_interval", { minutes });
export const notificationStatus = (requestAccess = false): Promise<NotificationStatus> => invoke("notification_status", { requestAccess });
export const sendTestNotification = (): Promise<NotificationDispatchResult> => invoke("send_test_notification");
export const setNotificationPreferences = (options: NotificationPreferences): Promise<DesktopSettings> => invoke("set_notification_preferences", { options });
export const setDisplayRules = (rules: DisplayRule[]): Promise<DesktopSettings> => invoke("set_display_rules", { rules });
export const setTimeZone = (timeZone: string | null): Promise<DesktopSettings> => invoke("set_time_zone", { timeZone });
export const setCalendarPreferences = (options: CalendarPreferences): Promise<DesktopSettings> => invoke("set_calendar_preferences", { options });
export const setWidgetPreferences = (kind: string, selection: WidgetPreferences): Promise<DesktopSettings> => invoke("set_widget_preferences", { kind, selection });
export const pendingWidget = (): Promise<string | null> => invoke("pending_widget");
export const onWidgetConfigure = (handler: () => void): Promise<UnlistenFn> => listen("widget-configure", handler);
export const setMenuBarSummary = (enabled: boolean): Promise<DesktopSettings> => invoke("set_menu_bar_summary", { enabled });
export const setMenuBarItems = (items: MenuBarItems): Promise<DesktopSettings> => invoke("set_menu_bar_items", { items });
export const setMenuBarSystemItems = (items: SystemMonitorItems): Promise<DesktopSettings> => invoke("set_menu_bar_system_items", { items });
export type MenuPreview = { mask: number; order: number[]; values: string[]; levels: number };
export const menuBarPreview = (): Promise<MenuPreview> => invoke("menu_bar_preview");
export const setMenuBarOrder = (order: number[]): Promise<DesktopSettings> => invoke("set_menu_bar_order", { order });
export const setMenuBarItemSpacing = (spacing: number): Promise<DesktopSettings> => invoke("set_menu_bar_item_spacing", { spacing });
export const setMenuBarNetworkLength = (direction: "upload" | "download", length: number): Promise<DesktopSettings> => invoke("set_menu_bar_network_length", { direction, length });
export const setPopoverItems = (items: PopoverItems): Promise<DesktopSettings> => invoke("set_popover_items", { items });
export const setDashboardItems = (items: DashboardItems): Promise<DesktopSettings> => invoke("set_dashboard_items", { items });
export const setMenuBarQuotaPeriod = (vendor: keyof MenuBarQuotaPeriods, period: MenuBarQuotaPeriod): Promise<DesktopSettings> => invoke("set_menu_bar_quota_period", { vendor, period });

export const onReport = (handler: (report: DesktopReport) => void): Promise<UnlistenFn> =>
  listen<DesktopReport>("report", (event) => handler(event.payload));

export const onEvent = (handler: (hud: HudEvent) => void): Promise<UnlistenFn> =>
  listen<HudEvent>("event", (event) => handler(event.payload));

export const onStatus = (handler: (next: DesktopStatus) => void): Promise<UnlistenFn> =>
  listen<DesktopStatus>("status", (event) => handler(event.payload));

export const onDesktopSettings = (handler: (next: DesktopSettings) => void): Promise<UnlistenFn> =>
  listen<DesktopSettings>("desktop-settings", (event) => handler(event.payload));

export const onNotificationStatus = (handler: (next: NotificationStatus) => void): Promise<UnlistenFn> =>
  listen<NotificationStatus>("notifications-status", (event) => handler(event.payload));

export const onWindowFocus = (handler: () => void): Promise<UnlistenFn> =>
  listen<boolean>("tauri://focus", () => handler());

export const onPopoverShown = (handler: (maxHeight: number) => void): Promise<UnlistenFn> =>
  listen<number>("popover-shown", (event) => handler(event.payload));

/** 把宿主计算出的当前屏幕弹窗最大逻辑高度同步到 CSS 变量。 */
export function applyPopoverMaxHeight(maxHeight: number): void {
  if (!Number.isFinite(maxHeight) || maxHeight <= 0) return;
  document.documentElement.style.setProperty("--popover-max-height", `${Math.floor(maxHeight)}px`);
}

/**
 * 把当前弹窗窗口的高度调成 `height`（逻辑像素），宽度保持不动。
 *
 * 由 Rust 侧按托盘所在目标屏幕的工作区与菜单栏安全高度夹紧并重新约束位置，
 * 避免从外接大屏切到本机内建屏时窗口超出屏幕、标题栏被菜单栏遮挡或底部按钮不可见。
 * 不在 tauri 里（纯 vite 预览）时静默跳过。
 */
export async function fitWindowHeight(height: number): Promise<number> {
  if (!isTauri()) return 720;
  const maxHeight = await invoke<number>("fit_popover_height", { height: Math.ceil(height) });
  applyPopoverMaxHeight(maxHeight);
  return maxHeight;
}
