import type { TokenBucket } from "$protocol/TokenBucket";
import type { UsageHistoryResponse } from "$protocol/UsageHistoryResponse";

/**
 * 触发这次取数的原因，决定要不要带上已知的存档修订号：
 *
 * - `"range"`：范围或筛选变了，这是一个新的查询键，必须取全量，不传修订号——
 *   修订号是整份存档的，不是某个区间的，旧区间的修订号不能替新区间背书。
 * - `"report"`：报告到达，键没变，带上已记的修订号，交给后端判断存档有没有变化。
 * - `"retry"`：用户显式要求重试，不信任缓存的修订号，强制取全量。
 */
export type HistoryReason = "range" | "report" | "retry";

/** 取数函数：命令层薄封装，不在这里直接依赖 `ipc.ts`，方便单测传假实现。 */
export type HistoryFetcher = (
  from: string,
  to: string,
  knownRevision: string | undefined,
) => Promise<UsageHistoryResponse>;

export interface HistoryState {
  data: TokenBucket[] | null;
  revision: string | undefined;
  error: string;
  acceptedKey: string;
  loading: boolean;
}

/**
 * 与界面无关的历史查询小状态机：按查询键发请求、丢弃过期响应、
 * 按存档修订号跳过不必要的数据替换、失败时只记错误不碰已有数据。
 *
 * 「旧响应作废」用一个自增序号判断是不是最新一次请求，比按键比对更简单，
 * 也不会漏判「同一个键的旧请求」——序号谁大听谁的。
 */
export function createHistoryLoader(fetcher: HistoryFetcher) {
  const state: HistoryState = {
    data: null,
    revision: undefined,
    error: "",
    acceptedKey: "",
    loading: false,
  };
  let requestId = 0;

  async function load(key: string, from: string, to: string, reason: HistoryReason): Promise<void> {
    const id = ++requestId;
    const knownRevision = reason === "report" && key === state.acceptedKey ? state.revision : undefined;
    state.loading = true;
    try {
      const response = await fetcher(from, to, knownRevision);
      if (id !== requestId) return; // 更新的请求已经发出，这份响应作废
      state.loading = false;
      state.acceptedKey = key;
      state.revision = response.revision;
      state.error = "";
      // "unchanged"：存档没变，data 保持原样，不做无意义的替换。
      if (response.kind === "changed") state.data = response.buckets;
    } catch (cause) {
      if (id !== requestId) return;
      state.loading = false;
      state.error = `历史用量读取失败：${cause instanceof Error ? cause.message : String(cause)}`;
    }
  }

  return { state, load };
}
