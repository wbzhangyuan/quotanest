import type { DashboardItems } from "$protocol/DashboardItems";
import type { DesktopPreferences } from "$protocol/DesktopPreferences";
import type { PopoverItems } from "$protocol/PopoverItems";
import type { QuotaWindow } from "$protocol/QuotaWindow";

export type ClaudePopoverMode = "off" | "standard" | "all";

export const claudePopoverModes: { id: ClaudePopoverMode; label: string }[] = [
  { id: "off", label: "关闭" },
  { id: "standard", label: "常规额度" },
  { id: "all", label: "含 Fable" },
];

export function claudePopoverMode(items: Pick<PopoverItems, "claude" | "claudeFable">): ClaudePopoverMode {
  if (items.claudeFable) return "all";
  return items.claude ? "standard" : "off";
}

export function withClaudePopoverMode(items: PopoverItems, mode: ClaudePopoverMode): PopoverItems {
  if (mode === "off") return { ...items, claude: false, claudeFable: false };
  if (mode === "standard") return { ...items, claude: true, claudeFable: false };
  return { ...items, claude: true, claudeFable: true };
}

export function popoverItems(preferences: DesktopPreferences): PopoverItems {
  return {
    codex: true,
    claude: true,
    claudeFable: true,
    antigravity: true,
    todayTokens: true,
    calendar: true,
    pomodoro: true,
    vendors: {},
    ...preferences.popoverItems,
    ...(preferences.popoverItems?.vendors ? { vendors: { ...preferences.popoverItems.vendors } } : {}),
  };
}

/** 判断某个来源在弹窗中是否开启显示；动态来源默认开启。 */
export function isPopoverVendorVisible(vendor: string, items: PopoverItems): boolean {
  if (vendor === "codex") return items.codex;
  if (vendor === "claude") return items.claude;
  if (vendor === "antigravity") return items.antigravity;
  return items.vendors?.[vendor] ?? true;
}

export function popoverDisplay(preferences: DesktopPreferences) {
  const items = popoverItems(preferences);
  return {
    vendors: (["codex", "claude", "antigravity"] as const).filter(vendor => items[vendor]),
    fable: items.claudeFable,
    tokens: items.todayTokens,
    calendar: items.calendar,
    pomodoro: items.pomodoro,
  };
}

export function dashboardItems(preferences?: DesktopPreferences | null): DashboardItems {
  return {
    codex: true,
    claude: true,
    antigravity: true,
    vendors: {},
    ...preferences?.dashboardItems,
    ...(preferences?.dashboardItems?.vendors ? { vendors: { ...preferences.dashboardItems.vendors } } : {}),
  };
}

/** 判断某个来源在主界面中是否开启显示；动态来源默认开启。 */
export function isDashboardVendorVisible(vendor: string, items: DashboardItems): boolean {
  if (vendor === "codex" || vendor === "gpt") return items.codex;
  if (vendor === "claude") return items.claude;
  if (vendor === "antigravity") return items.antigravity;
  return items.vendors?.[vendor] ?? true;
}

/** 只过滤显示项，不筛选额度周期；Fable 家族与 core 的标识一致。 */
export function popoverQuotas(quotas: QuotaWindow[], general: boolean, fable: boolean): QuotaWindow[] {
  return quotas.filter(quota => quota.vendor === "claude" && ["fable", "fable5"].includes(quota.modelFamily?.toLowerCase() ?? "") ? fable : general);
}
