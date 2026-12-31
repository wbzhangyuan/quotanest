import { describe, expect, it, vi } from "vitest";
import type { DisplayRule } from "$protocol/DisplayRule";
import type { DesktopSettings } from "$protocol/DesktopSettings";
import { ruleSaveQueue } from "./rule-save-queue";

const base: DisplayRule = { vendor: "codex", accountKey: null, email: null, menuBar: true, popover: true, textWarning: true, messagePush: false, warningPercent: 20, messagePushIntervalMinutes: null, quotaFetchIntervalSeconds: null };
function harness(initial: DisplayRule[] = []) {
  let stored = initial;
  const requests: { rules: DisplayRule[]; resolve: (value: DesktopSettings) => void; reject: (cause: unknown) => void }[] = [];
  const changed = vi.fn();
  const failed = vi.fn();
  const queue = ruleSaveQueue({
    read: () => stored,
    write: rules => new Promise((resolve, reject) => { requests.push({ rules, resolve, reject }); }),
    saved: value => { stored = value.preferences.displayRules; }, changed, failed,
  });
  const succeed = (index: number) => requests[index].resolve({ preferences: { displayRules: requests[index].rules } } as DesktopSettings);
  return { queue, requests, changed, failed, succeed, stored: () => stored };
}

describe("连续预警规则保存", () => {
  it("数字失焦后立即切换开关，两次意图可见且串行持久化", async () => {
    const h = harness();
    const first = h.queue.enqueue(base, { warningPercent: 30 });
    const second = h.queue.enqueue(base, { textWarning: false });
    expect(h.requests).toHaveLength(1);
    expect(h.changed).toHaveBeenLastCalledWith([{ ...base, warningPercent: 30, textWarning: false }]);
    h.succeed(0); expect(await first).toBe(true);
    expect(h.requests[1].rules).toEqual([{ ...base, warningPercent: 30, textWarning: false }]);
    h.succeed(1); expect(await second).toBe(true);
    expect(h.changed).toHaveBeenLastCalledWith(null);
  });

  it("失败字段回退，但后续开关仍保存，不夹带失败数值", async () => {
    const h = harness([{ ...base, warningPercent: 25 }]);
    const first = h.queue.enqueue(base, { warningPercent: 30 });
    const second = h.queue.enqueue(base, { textWarning: false });
    h.requests[0].reject(new Error("disk full"));
    expect(await first).toBe(false);
    expect(h.failed).toHaveBeenCalledOnce();
    expect(h.requests[1].rules).toEqual([{ ...base, warningPercent: 25, textWarning: false }]);
    h.succeed(1); expect(await second).toBe(true);
    expect(h.stored()).toEqual([{ ...base, warningPercent: 25, textWarning: false }]);
  });

  it("不同账号交错编辑及同一开关反复切换保留各自最后意图", async () => {
    const h = harness();
    const other = { ...base, accountKey: "another" };
    const edits = [h.queue.enqueue(base, { messagePush: true }), h.queue.enqueue(other, { warningPercent: 45 }), h.queue.enqueue(base, { messagePush: false })];
    for (let i = 0; i < edits.length; i++) { expect(h.requests).toHaveLength(i + 1); h.succeed(i); expect(await edits[i]).toBe(true); }
    expect(h.stored()).toEqual([{ ...other, warningPercent: 45 }, base]);
  });

  it("更新规则时沿用报告中当前邮箱，保留其他已保存字段", async () => {
    const h = harness([{ ...base, email: "old@example.com", menuBar: false }]);
    const edit = h.queue.enqueue({ ...base, email: "current@example.com" }, { warningPercent: 30 });
    expect(h.requests[0].rules).toEqual([{ ...base, email: "current@example.com", menuBar: false, warningPercent: 30 }]);
    h.succeed(0); expect(await edit).toBe(true);
  });

  it("单次失败释放保存状态，重试能读取最新成功设置", async () => {
    const h = harness();
    const first = h.queue.enqueue(base, { warningPercent: 35 });
    h.requests[0].reject("unavailable"); expect(await first).toBe(false);
    expect(h.changed).toHaveBeenLastCalledWith(null);
    const retry = h.queue.enqueue(base, { warningPercent: 40 });
    h.succeed(1); expect(await retry).toBe(true);
    const next = h.queue.enqueue(base, { messagePush: true });
    expect(h.requests[2].rules[0].warningPercent).toBe(40);
    h.succeed(2); await next;
  });
});
