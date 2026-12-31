import { describe, expect, it } from "vitest";
import type { DesktopPreferences } from "$protocol/DesktopPreferences";
import type { QuotaWindow } from "$protocol/QuotaWindow";
import { claudePopoverMode, dashboardItems, isDashboardVendorVisible, popoverDisplay, popoverQuotas, withClaudePopoverMode } from "./popover-display";

const preferences = (items: object, rules: object[] = []) => ({
  menuBarItems: { codex: false, claude: false, claudeFable: false, antigravity: false, todayTokens: false },
  popoverItems: { codex: true, claude: true, claudeFable: true, antigravity: true, todayTokens: true, ...items },
  displayRules: rules,
}) as DesktopPreferences;
const windows = [
  { id: "short", vendor: "claude", modelFamily: null, windowDurationSeconds: 18000 },
  { id: "weekly", vendor: "claude", modelFamily: null, windowDurationSeconds: 604800 },
  { id: "fable", vendor: "claude", modelFamily: "Fable", windowDurationSeconds: 604800 },
  { id: "fable5", vendor: "claude", modelFamily: "fable5", windowDurationSeconds: 604800 },
] as QuotaWindow[];

describe("独立弹窗显示", () => {
  it("菜单栏全关不影响弹窗；Fable 单开不增加 Token 来源", () => {
    expect(popoverDisplay(preferences({})).vendors).toEqual(["codex", "claude", "antigravity"]);
    expect(popoverDisplay(preferences({ codex: false, claude: false, antigravity: false }))).toEqual({ vendors: [], fable: true, tokens: true, calendar: true, pomodoro: true });
    expect(popoverDisplay(preferences({ antigravity: false })).vendors).toEqual(["codex", "claude"]);
  });
  it("旧账号显示值不再覆盖独立的弹窗开关", () => {
    const rule = { vendor: "claude", accountKey: null, popover: true };
    expect(popoverDisplay(preferences({ codex: false, claude: false, claudeFable: false, antigravity: false, todayTokens: false }, [rule]))).toEqual({ vendors: [], fable: false, tokens: false, calendar: true, pomodoro: true });
    expect(popoverDisplay(preferences({}, [{ ...rule, popover: false }]))).toEqual({ vendors: ["codex", "claude", "antigravity"], fable: true, tokens: true, calendar: true, pomodoro: true });
  });
  it("Token 开关不改变额度来源和窗口周期", () => {
    expect(popoverDisplay(preferences({ todayTokens: false })).vendors).toEqual(["codex", "claude", "antigravity"]);
    expect(popoverQuotas(windows, true, false).map(q => q.id)).toEqual(["short", "weekly"]);
    expect(popoverQuotas(windows, false, true).map(q => q.id)).toEqual(["fable", "fable5"]);
    expect(popoverQuotas(windows, true, true)).toEqual(windows);
    expect(popoverQuotas(windows, false, false)).toEqual([]);
  });
  it("关闭其他功能不改变 Token 和额度显示", () => {
    expect(popoverDisplay(preferences({ calendar: false, pomodoro: false }))).toEqual({ vendors: ["codex", "claude", "antigravity"], fable: true, tokens: true, calendar: false, pomodoro: false });
  });
  it("主界面显示默认全开并可按工具独立隐藏", () => {
    expect(dashboardItems(null)).toEqual({ codex: true, claude: true, antigravity: true, vendors: {} });
    const items = dashboardItems({ ...preferences({}), dashboardItems: { codex: false, claude: true, antigravity: false, vendors: { pi: false, opencode: true } } });
    expect(isDashboardVendorVisible("codex", items)).toBe(false);
    expect(isDashboardVendorVisible("gpt", items)).toBe(false);
    expect(isDashboardVendorVisible("claude", items)).toBe(true);
    expect(isDashboardVendorVisible("antigravity", items)).toBe(false);
    expect(isDashboardVendorVisible("pi", items)).toBe(false);
    expect(isDashboardVendorVisible("opencode", items)).toBe(true);
    expect(isDashboardVendorVisible("other", items)).toBe(true);
  });
  it("Claude 弹窗三联选项在关闭、常规额度、含 Fable 间正确切换并兼容旧组合", () => {
    const base = { codex: true, claude: true, claudeFable: true, antigravity: true, todayTokens: true, calendar: true, pomodoro: true, vendors: {} };
    expect(claudePopoverMode({ claude: false, claudeFable: false })).toBe("off");
    expect(claudePopoverMode({ claude: true, claudeFable: false })).toBe("standard");
    expect(claudePopoverMode({ claude: true, claudeFable: true })).toBe("all");
    expect(claudePopoverMode({ claude: false, claudeFable: true })).toBe("all");
    expect(withClaudePopoverMode(base, "off")).toMatchObject({ claude: false, claudeFable: false, codex: true, antigravity: true });
    expect(withClaudePopoverMode(base, "standard")).toMatchObject({ claude: true, claudeFable: false, codex: true });
    expect(withClaudePopoverMode({ ...base, claude: false, claudeFable: false }, "all")).toMatchObject({ claude: true, claudeFable: true });
  });
});
