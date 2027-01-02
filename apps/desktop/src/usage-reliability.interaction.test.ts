import { mount, tick, unmount } from "svelte";
import { afterEach, expect, it, vi } from "vitest";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import AnnualSummary from "../../../plugins/usage/ui/AnnualSummary.svelte";
import Dashboard from "../../../plugins/usage/ui/Dashboard.svelte";
import { sampleSummary } from "./lib/annual-fixture";

let component: ReturnType<typeof mount>;
afterEach(async () => {
  if (component) await unmount(component);
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

const button = (text: string) => Array.from(document.querySelectorAll("button"))
  .find(el => el.textContent?.trim() === text)!;

function host() {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  const handlers = new Map<string, (data?: unknown) => void>();
  const report = {
    report: { schemaVersion: 1, generatedAt: new Date().toISOString(), notices: {}, accounts: [], sessions: [], turns: [], usage: [], quotas: [] },
    currentQuotas: {}, menuBarQuotaOptions: {},
  };
  const annual = vi.fn(async (year: number) => {
    if (year === 2025) throw new Error("模拟查询失败");
    return { kind: "changed", revision: "1", summary: sampleSummary };
  });
  const capability = vi.fn(async (method: string, params: { year: number }) => {
    switch (method) {
      case "usage.report": return report;
      case "usage.refresh": handlers.get("refresh")?.(); return;
      case "usage.annual": return annual(params.year);
      case "usage.history": return { kind: "changed", revision: "1", buckets: [] };
      case "usage.lan-peers": return [];
      case "preferences.read": return { preferences: { timeZone: "UTC" } };
      default: return null;
    }
  });
  const subscribe = vi.fn(async (name: string, fn: () => void) => {
    handlers.set(name, fn);
    return () => handlers.delete(name);
  });
  const context = { pluginId: "usage", capability, subscribe, mountSlot: () => () => {} } as unknown as PluginContext;
  return { context, handlers, annual, subscribe, capability, report };
}

it("年度首屏和手动刷新各查一次，切年失败后旧图不可导出", async () => {
  const { context, annual } = host();
  component = mount(AnnualSummary, { target: document.body, props: { context, initialYear: 2026 } });
  await vi.waitFor(() => expect(button("下载高清图片").disabled).toBe(false));
  expect(annual).toHaveBeenCalledTimes(1);
  button("手动刷新").click();
  await vi.waitFor(() => expect(annual).toHaveBeenCalledTimes(2));
  button("2025 年").click();
  await tick();
  expect(button("下载高清图片").disabled).toBe(true);
  await vi.waitFor(() => expect(document.body.textContent).toContain("模拟查询失败"));
  expect(button("下载高清图片").disabled).toBe(true);
});

it("部分订阅失败后重试只补缺失监听，概览不拉取速度，来源消失恢复全部", async () => {
  const { context, capability, subscribe, handlers, report } = host();
  const original = subscribe.getMockImplementation()!;
  let fail = true;
  subscribe.mockImplementation(async (name, fn) => {
    if (name === "status" && fail) { fail = false; throw new Error("断线"); }
    return original(name, fn);
  });
  component = mount(Dashboard, { target: document.body, props: { context } });
  await vi.waitFor(() => expect(button("重试")).toBeTruthy());
  button("重试").click();
  await vi.waitFor(() => expect(button("重试")).toBeUndefined());
  expect(subscribe.mock.calls.filter(([name]) => name === "report")).toHaveLength(1);
  expect(subscribe.mock.calls.filter(([name]) => name === "status")).toHaveLength(2);
  handlers.get("report")!({ ...report, report: { ...report.report, accounts: [{ vendor: "pi", key: "a" }] } });
  await vi.waitFor(() => expect(button("Pi")).toBeTruthy());
  button("Pi").click();
  await tick();
  expect(button("Pi").getAttribute("aria-pressed")).toBe("true");
  handlers.get("report")!(report);
  await vi.waitFor(() => expect(button("全部平台").getAttribute("aria-pressed")).toBe("true"));
  expect(capability.mock.calls.map(([m]) => m)).not.toContain("usage.speeds");
});
