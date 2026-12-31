// 旧组件路径的兼容测试入口；正式应用从已安装的资源包动态挂载。
import * as ipc from "../ipc";
import { version as appVersion } from "../../src-tauri/tauri.conf.json";
import type { PluginContext } from "../../../../packages/plugin-sdk/src";
export function legacyContext(): PluginContext {
  const commands: Record<string, (p: any) => Promise<unknown>> = {
    "preferences.read": () => ipc.desktopSettings(), "usage.status": () => ipc.status(), "usage.report": () => ipc.reportSnapshot(),
    "usage.history": p => ipc.usageHistory(p.start,p.end,p.knownRevision), "usage.histogram": p => ipc.usageHistogram(p.boundaries,p.vendors,p.knownRevision),
    "usage.speeds": p => ipc.usageSpeeds(p.start,p.end), "usage.annual": p => ipc.usageAnnual(p.year,p.timeZone,p.vendors,p.knownRevision),
    "usage.lan-peers": () => ipc.lanPeers(), "usage.lan-peer-save": p => ipc.saveLanPeer(p.peer),
    "usage.lan-peer-remove": p => ipc.removeLanPeer(p.id), "usage.lan-peer-test": p => ipc.testLanPeer(p.id,p.year,p.timeZone),
    "usage.export": p => ipc.exportUsageCsv(p.csv), "usage.export-image": p => ipc.exportUsageImage(p.pngBase64,p.year), "usage.refresh": () => ipc.refresh(),
    "usage.rules": p => ipc.setDisplayRules(p.rules), "usage.dashboard": p => ipc.setDashboardItems(p.items), "display.items": p => ipc.setPopoverItems(p.items), "calendar.events": p => ipc.calendarEvents(p.start,p.end,p.requestAccess),
    "notch.status": () => ipc.notchStatus(), "window.settings": () => ipc.openSettings(),
    "notifications.status": () => ipc.notificationStatus(false),
    "notifications.send": () => ipc.sendTestNotification(),
  };
  return { pluginId: "legacy", contribution: { id: "legacy", slot: "dashboard", title: "兼容入口" }, timeZone: null, appVersion,
    command: async () => { throw new Error("兼容组件不调用插件后台"); }, listen: async () => () => {},
    capability: async <T>(method: string, params: unknown) => { if (!commands[method]) throw new Error("不支持的兼容调用"); return await commands[method](params) as T; },
    subscribe: async <T>(event: string, handler: (payload: T) => void) => {
      const callback = handler as (value: any) => void;
      if (event === "report") return ipc.onReport(callback);
      if (event === "status") return ipc.onStatus(callback);
      if (event === "desktop-settings") return ipc.onDesktopSettings(callback);
      if (event === "notifications-status") return ipc.onNotificationStatus(callback);
      if (event === "focus") return ipc.onWindowFocus(() => callback(undefined));
      if (event === "refresh" || event === "plugins-changed") return () => {};
      throw new Error("不支持的兼容事件");
    }, listSlot: async () => [], mountSlot: () => () => {},
  };
}
