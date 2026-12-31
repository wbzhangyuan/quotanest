import { describe, expect, it, vi } from "vitest";
import type { TokenBucket } from "$protocol/TokenBucket";
import type { UsageHistoryResponse } from "$protocol/UsageHistoryResponse";
import { createHistoryLoader, type HistoryFetcher } from "./history-loader";

const bucket = (model: string): TokenBucket => ({
  start: "2026-09-01T00:00:00.000000Z", vendor: "codex", model, input: 1, output: 0, cacheRead: 0, cacheWrite: 0,
});

describe("历史查询加载器", () => {
  it("取数失败时记录错误，已有数据不被清空", async () => {
    let call = 0;
    const fetcher: HistoryFetcher = async () => {
      call++;
      if (call === 1) return { kind: "changed", revision: "1", buckets: [bucket("m1")] };
      throw new Error("网络错误");
    };
    const loader = createHistoryLoader(fetcher);

    await loader.load("k", "a", "b", "range");
    expect(loader.state.data).toEqual([bucket("m1")]);

    await loader.load("k", "a", "b", "report");
    expect(loader.state.error).toContain("网络错误");
    expect(loader.state.data).toEqual([bucket("m1")]);
  });

  it("先发出的旧请求晚到时不能覆盖后发请求的结果", async () => {
    let resolveFirst!: (value: UsageHistoryResponse) => void;
    let resolveSecond!: (value: UsageHistoryResponse) => void;
    const pending: Promise<UsageHistoryResponse>[] = [
      new Promise((resolve) => { resolveFirst = resolve; }),
      new Promise((resolve) => { resolveSecond = resolve; }),
    ];
    let call = 0;
    const fetcher: HistoryFetcher = () => pending[call++];
    const loader = createHistoryLoader(fetcher);

    const first = loader.load("k1", "a1", "b1", "range");
    const second = loader.load("k2", "a2", "b2", "range");

    resolveSecond({ kind: "changed", revision: "2", buckets: [bucket("later")] });
    await second;
    expect(loader.state.data).toEqual([bucket("later")]);
    expect(loader.state.acceptedKey).toBe("k2");

    resolveFirst({ kind: "changed", revision: "1", buckets: [bucket("earlier")] });
    await first;
    expect(loader.state.data).toEqual([bucket("later")]);
    expect(loader.state.acceptedKey).toBe("k2");
  });

  it("修订号未变时不替换数据，也不会另外多取一次", async () => {
    // 第二次调用只有真的带上修订号 1 才算「没变」；不带（或带错）就回一份
    // 不同的新桶，这样「没有真的比对修订号」会让下面的相等断言变红。
    let calls = 0;
    const fetcher = vi.fn<HistoryFetcher>(async (_from, _to, knownRevision) => {
      calls++;
      if (calls === 1) return { kind: "changed", revision: "1", buckets: [bucket("first")] };
      if (knownRevision === "1") return { kind: "unchanged", revision: "1" };
      return { kind: "changed", revision: "1", buckets: [bucket("second")] };
    });
    const loader = createHistoryLoader(fetcher);

    await loader.load("k", "a", "b", "range");
    expect(loader.state.data).toEqual([bucket("first")]);

    await loader.load("k", "a", "b", "report");
    expect(loader.state.data).toEqual([bucket("first")]);
    expect(loader.state.error).toBe("");
    expect(fetcher).toHaveBeenCalledTimes(2);
  });

  it("修订号未变时 data 保持原来那个数组引用，不产生新引用", async () => {
    // 组件那侧把 `history` 存成 `$state.raw`，靠引用比较决定要不要触发依赖它的
    // `$derived` 重算（Dashboard.svelte 的 syncHistory）；这条用例钉住加载器这一层
    // 的前提：`kind: "unchanged"` 时绝不能替换 `state.data` 指向的数组，哪怕内容
    // 长得一样。改坏了（比如误把响应里带回的桶原样赋值）这里就会红。
    let calls = 0;
    const fetcher: HistoryFetcher = async () => {
      calls++;
      if (calls === 1) return { kind: "changed", revision: "1", buckets: [bucket("first")] };
      return { kind: "unchanged", revision: "1" };
    };
    const loader = createHistoryLoader(fetcher);

    await loader.load("k", "a", "b", "range");
    const first = loader.state.data;

    await loader.load("k", "a", "b", "report");
    expect(loader.state.data).toBe(first);
  });
});
