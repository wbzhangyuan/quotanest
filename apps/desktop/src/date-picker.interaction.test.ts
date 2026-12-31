import { mount, tick, unmount } from "svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import type { DesktopReport } from "../../../packages/plugin-sdk/src/host";
import Dashboard from "../../../plugins/usage/ui/Dashboard.svelte";
import CalendarSettings from "../../../plugins/calendar/ui/CalendarSettings.svelte";
import { defaultCalendarPreferences } from "./lib/calendar-display";

// UTC 仍是 12 月 1 日，应用时区已进入 12 月 2 日。
const now = new Date("2026-12-01T16:20:00Z");
const timeZone = "Asia/Shanghai";
let component: ReturnType<typeof mount> | undefined;

beforeEach(() => {
  vi.stubEnv("TZ", "UTC");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(now);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  // 模拟 DOM 缺少顶层浮层 API，日期格、事件和表单仍由组件挂载后生成。
  HTMLElement.prototype.showPopover ??= () => {};
  HTMLElement.prototype.hidePopover ??= () => {};
  HTMLDialogElement.prototype.showModal ??= function () { this.open = true; };
  HTMLDialogElement.prototype.close ??= function () {
    this.open = false;
    this.dispatchEvent(new Event("close"));
  };
});

afterEach(async () => {
  if (component) await unmount(component);
  component = undefined;
  document.body.replaceChildren();
  vi.useRealTimers();
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
});

const dialog = () => document.querySelector<HTMLDialogElement>("#custom-title")!.closest("dialog")!;
const custom = () => Array.from(document.querySelectorAll<HTMLButtonElement>('[aria-label="统计时间范围"] button')).find(button => button.textContent === "自定义")!;
const input = (edge: "start" | "end") => document.querySelector<HTMLButtonElement>(`#custom-${edge}`)!;
const panel = (id: string) => document.getElementById(`${id}-calendar`)!;
const day = (id: string, date: string) => panel(id).querySelector<HTMLButtonElement>(`[data-date="${date}"]`)!;

async function click(button: HTMLButtonElement) {
  button.click();
  await tick();
}

async function choose(edge: "start" | "end", date: string) {
  await click(input(edge));
  const button = day(`custom-${edge}`, date);
  expect(button?.disabled, date).toBe(false);
  await click(button);
}

function range(start: string, end: string) {
  expect(input("start").textContent).toContain(start.replaceAll("-", "/"));
  expect(input("end").textContent).toContain(end.replaceAll("-", "/"));
}

async function apply() {
  await click(dialog().querySelector<HTMLButtonElement>('button[type="submit"]')!);
}

async function openDashboard(initialNow: Date, initialPage = "overview") {
  const report: DesktopReport = {
    report: { schemaVersion: 1, generatedAt: now.toISOString(), notices: {}, accounts: [], sessions: [], turns: [], usage: [], quotas: [] },
    currentQuotas: {}, menuBarQuotaOptions: {},
  };
  const history = vi.fn();
  const context: PluginContext = {
    pluginId: "usage", contribution: { id: "dashboard", slot: "dashboard", title: "用量" }, timeZone,
    capability: async <T>(method: string, params: unknown) => {
      switch (method) {
        case "preferences.read": return { preferences: { timeZone } } as T;
        case "usage.report": return report as T;
        case "usage.history":
          history(params);
          return { kind: "changed", revision: "test", buckets: [] } as T;
        case "usage.histogram": return { kind: "changed", revision: "test", buckets: [] } as T;
        case "usage.speeds": return [] as T;
        default: return null as T;
      }
    },
    command: async () => { throw new Error("日期用例不调用插件后台"); },
    listen: async () => () => {}, subscribe: async () => () => {}, mountSlot: () => () => {},
  };
  component = mount(Dashboard, { target: document.body, props: { context, initialNow, initialTimeZone: timeZone, initialPage, initialReport: report } });
  await tick();
  await click(custom());
  await apply();
  expect(custom().getAttribute("aria-pressed")).toBe("true");
  await click(custom());
  expect(dialog().open).toBe(true);
  return history;
}

const oldDay = new Date("2026-11-29T08:00:00Z");

describe("自定义时间范围弹窗", () => {
  it.each(["overview", "usage"])("%s 从 11/29 单日选择开始 11/30，提交后查询新的单日与前一天", async page => {
    const history = await openDashboard(oldDay, page);
    range("2026-11-29", "2026-11-29");
    await choose("start", "2026-11-30");
    range("2026-11-30", "2026-11-30");
    await apply();
    expect(dialog().open).toBe(false);
    expect(custom().getAttribute("aria-pressed")).toBe("true");
    await vi.waitFor(() => expect(history).toHaveBeenLastCalledWith({ start: "2026-11-28T16:00:00.000Z", end: "2026-11-30T16:00:00.000Z", knownRevision: undefined }));
  });

  it("11/29 单日的开始框可选应用时区今天，两个日历都禁用未来日", async () => {
    expect(new Date().getDate()).toBe(1);
    await openDashboard(oldDay);
    range("2026-11-29", "2026-11-29");
    await click(input("end"));
    expect(day("custom-end", "2026-12-03").disabled).toBe(true);
    await click(input("end"));
    await click(input("start"));
    expect(day("custom-start", "2026-12-03").disabled).toBe(true);
    expect(day("custom-start", "2026-12-02").getAttribute("aria-current")).toBe("date");
    const today = panel("custom-start").querySelector<HTMLButtonElement>(".calendar-footer button")!;
    expect(today.textContent).toBe("今天");
    expect(today.disabled).toBe(false);
    await click(today);
    range("2026-12-02", "2026-12-02");
  });

  it("结束提早到开始前时回退开始，顺序有效的修改保留另一端", async () => {
    await openDashboard(oldDay, "usage");
    await choose("start", "2026-11-25");
    await choose("end", "2026-11-30");
    range("2026-11-25", "2026-11-30");
    await choose("end", "2026-11-20");
    range("2026-11-20", "2026-11-20");
    await choose("end", "2026-11-30");
    range("2026-11-20", "2026-11-30");
    await choose("start", "2026-11-25");
    range("2026-11-25", "2026-11-30");
  });

  it("包含首尾的 183 天可应用，184 天显示错误，取消后重开恢复已应用日期", async () => {
    await openDashboard(new Date("2026-06-03T00:20:00+08:00"));
    await click(input("end"));
    await click(panel("custom-end").querySelector<HTMLButtonElement>(".calendar-footer button")!);
    range("2026-06-03", "2026-12-02");
    await apply();
    expect(dialog().open).toBe(false);
    expect(custom().getAttribute("aria-pressed")).toBe("true");

    await click(custom());
    await choose("start", "2026-06-02");
    await apply();
    expect(dialog().open).toBe(true);
    expect(dialog().querySelector('[role="alert"]')?.textContent).toBe("请选择 1 至 183 天的有效日期范围");
    await click(Array.from(dialog().querySelectorAll("button")).find(button => button.textContent === "取消")!);
    expect(dialog().open).toBe(false);
    await click(custom());
    range("2026-06-03", "2026-12-02");
    expect(dialog().querySelector('[role="alert"]')).toBeNull();
  });
});

it.each([
  { anchor: "1900-02-02", blocked: "1900-01-31", chosen: "1900-02-01" },
  { anchor: "2100-10-30", blocked: "2100-11-01", chosen: "2100-10-31" },
])("大周参考日期保留边界 $chosen 和原设置回调", async ({ anchor, blocked, chosen }) => {
  const id = "calendar-big-week-date";
  const options = { ...defaultCalendarPreferences, workSchedule: "alternating" as const, bigWeekStart: anchor };
  const onsave = vi.fn(async () => {});
  component = mount(CalendarSettings, { target: document.body, props: { options, timeZone, onsave } });
  await click(document.querySelector<HTMLButtonElement>(`#${id}`)!);
  expect(day(id, blocked).disabled).toBe(true);
  await click(day(id, blocked));
  expect(onsave).not.toHaveBeenCalled();
  expect(day(id, chosen).disabled).toBe(false);
  await click(day(id, chosen));
  expect(onsave).toHaveBeenCalledExactlyOnceWith({ ...options, bigWeekStart: chosen });
});
