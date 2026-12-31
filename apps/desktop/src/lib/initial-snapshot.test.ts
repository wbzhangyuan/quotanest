import { describe, expect, it } from "vitest";
import { initialSnapshot } from "./initial-snapshot";

describe("初始快照与事件竞态", () => {
  it.each(["value", "null", "failure"])("事件到达后忽略迟到的 %s", async outcome => {
    const seen: (string | null)[] = [];
    const stream = initialSnapshot<string | null>(value => seen.push(value));
    let resolve!: (value: string | null) => void;
    let reject!: (cause: unknown) => void;
    let failed = false;
    const pending = stream.load(() => new Promise((ok, no) => { resolve = ok; reject = no; }), () => { failed = true; });
    stream.accept("new");
    if (outcome === "failure") reject(new Error("old failure"));
    else resolve(outcome === "null" ? null : "old");
    await pending;
    expect(seen).toEqual(["new"]);
    expect(failed).toBe(false);
  });
  it("先收到事件时无需请求初值", async () => {
    const seen: string[] = [];
    const stream = initialSnapshot<string>(value => seen.push(value));
    stream.accept("event");
    await stream.load(async () => { throw new Error("不应读取"); }, () => seen.push("failure"));
    expect(seen).toEqual(["event"]);
  });
  it("卸载后忽略快照和事件", async () => {
    const seen: string[] = [];
    const stream = initialSnapshot<string>(value => seen.push(value));
    const pending = stream.load(async () => "snapshot");
    stream.dispose();
    stream.accept("event");
    await pending;
    expect(seen).toEqual([]);
  });
});
