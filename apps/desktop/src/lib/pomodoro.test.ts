import { describe, expect, it } from "vitest";
import { countdownLabel, phaseSeconds, remainingSeconds } from "./pomodoro";
describe("番茄钟计时", () => {
  it("暂停保留剩余时间；运行按截止时刻恢复，包含后台与休眠", () => {
    expect(remainingSeconds(null, 60, 999999)).toBe(60);
    expect(remainingSeconds(100000, 90, 40500)).toBe(60);
    expect(remainingSeconds(100000, 90, 600000)).toBe(0);
  });
  it("专注和休息时长正确，最后不足一秒时不提前完成", () => {
    expect(countdownLabel(phaseSeconds("focus"))).toBe("25:00");
    expect(countdownLabel(phaseSeconds("break"))).toBe("05:00");
    expect(remainingSeconds(1000, 1, 999)).toBe(1);
    expect(remainingSeconds(1000, 1, 1000)).toBe(0);
  });
});

import { get } from "svelte/store";
import { vi } from "vitest";
import { createPomodoroFeed } from "../../../../plugins/pomodoro/ui/lib/pomodoro-feed";
import type { PluginContext } from "../../../../packages/plugin-sdk/src";
const sample = { phase: "focus" as const, startedAt: 1, endedAt: 2, completed: false };
function fixture(count: number) {
  let total = count;
  const handlers = new Map<string, (value: any) => void>();
  const state = () => ({ phase: "focus", remainingMs: 1500000, completed: false, active: null, records: [], recordCount: total });
  const command = vi.fn(async (name: string, params?: any): Promise<any> => name === "state" ? state() : { records: Array.from({length: Math.min(params.limit, params.total - params.offset)}, () => sample), next: Math.min(params.offset + params.limit, params.total), total: params.total });
  const off = vi.fn();
  const context = { command, listen: vi.fn(async (name: string, handler: (value: any) => void) => { handlers.set(name, handler); return off; }) } as unknown as PluginContext;
  return { context, command, off, handlers, emit: (count: number) => { total = count; handlers.get("state")?.(state()); } };
}
it("计时卡不取历史，报表分页并仅补新增记录", async () => {
  const f = fixture(2050); const feed = createPomodoroFeed(f.context, true); const stop = feed.subscribe(() => {});
  try {
    await vi.waitFor(() => expect(get(feed).snapshot?.records).toHaveLength(2050));
    expect(f.command.mock.calls.filter(c => c[0] === "history").map(c => c[1].offset)).toEqual([0,1024,2048]);
    f.emit(2051);
    await vi.waitFor(() => expect(get(feed).snapshot?.records).toHaveLength(2051));
    expect(f.command.mock.calls.at(-1)).toEqual(["history", {offset:2050,limit:1024,total:2051}]);
  } finally { stop(); }
  const small = fixture(100000); const timer = createPomodoroFeed(small.context); const close = timer.subscribe(() => {});
  try { await vi.waitFor(() => expect(get(timer).loading).toBe(false)); expect(small.command).toHaveBeenCalledTimes(1); expect(get(timer).snapshot?.records).toEqual([]); }
  finally { close(); }
  expect(f.off).toHaveBeenCalledTimes(2);
});
it("旧历史页晚到不能覆盖新状态，失败保留已载入历史并能重试", async () => {
  const f = fixture(1); let resolve!: (value:any) => void;
  const original = f.command.getMockImplementation()!;
  f.command.mockImplementation(async (name, params) => name === "history" && params.total === 1 ? new Promise(done => {resolve = done;}) : original(name, params));
  const feed = createPomodoroFeed(f.context,true); const stop = feed.subscribe(() => {});
  try {
    await vi.waitFor(() => expect(resolve).toBeDefined()); f.emit(2);
    await vi.waitFor(() => expect(get(feed).snapshot?.records).toHaveLength(2));
    resolve({records:[sample],next:1,total:1}); await Promise.resolve();
    expect(get(feed).snapshot?.records).toHaveLength(2);
    f.command.mockRejectedValueOnce(Error("read failed")); await feed.refresh();
    expect(get(feed).error).toContain("read failed"); expect(get(feed).snapshot?.records).toHaveLength(2);
    await feed.refresh(); expect(get(feed).error).toBe("");
  } finally { stop(); }
});
