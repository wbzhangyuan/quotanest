import { writable } from "svelte/store";
import type { PluginContext } from "../../../../packages/plugin-sdk/src";
import type { PomodoroSnapshot } from "$protocol/PomodoroSnapshot";
import type { PomodoroRecord } from "$protocol/PomodoroRecord";

type TimerState = PomodoroSnapshot & { recordCount: number };
type HistoryPage = { records: PomodoroRecord[]; next: number; total: number };

// 计时只传小型状态；报表按固定记录数分页读取，之后只补新增记录。
export function createPomodoroFeed(context: PluginContext, withHistory = false) {
  let refresh = async () => {};
  const store = writable<{ snapshot: PomodoroSnapshot | null; loading: boolean; error: string }>({ snapshot: null, loading: true, error: "" }, set => {
    let disposed = false;
    let version = 0;
    let current: PomodoroSnapshot | null = null;
    let records: PomodoroRecord[] = [];
    const listeners: (() => void)[] = [];
    const keep = (off: () => void) => disposed ? off() : listeners.push(off);
    const accept = async (state: TimerState, requested: number) => {
      if (!Number.isSafeInteger(state.recordCount) || state.recordCount < 0) throw new Error("计时状态无效，请重新读取");
      const chunks: PomodoroRecord[][] = [];
      const retained = state.recordCount >= records.length ? records : [];
      let offset = retained.length;
      while (withHistory && offset < state.recordCount) {
        if (disposed || requested !== version) return;
        const page = await context.command<HistoryPage>("history", { offset, limit: 1024, total: state.recordCount });
        if (page.total !== state.recordCount || page.next <= offset || page.next > state.recordCount || page.next - offset !== page.records.length || page.records.length > 1024) throw new Error("历史分页无效，请重新读取");
        chunks.push(page.records); offset = page.next;
      }
      if (!disposed && requested === version) {
        if (withHistory) records = chunks.length ? retained.concat(...chunks) : retained;
        current = { ...state, records: withHistory ? records : [] };
        set({ snapshot: current, loading: false, error: "" });
      }
    };
    const failed = (cause: unknown, requested: number) => { if (!disposed && requested === version) set({ snapshot: current, loading: false, error: String(cause) }); };
    refresh = async () => {
      const requested = ++version;
      try { const state = await context.command<TimerState>("state"); await accept(state, requested); }
      catch (cause) { failed(cause, requested); }
    };
    void (async () => {
      try {
        keep(await context.listen<TimerState>("state", state => { const requested = ++version; void accept(state, requested).catch(cause => failed(cause, requested)); }));
        keep(await context.listen<string>("error", error => { if (!disposed) { version++; set({ snapshot: current, loading: false, error }); } }));
      } catch (cause) { failed(`订阅计时状态失败：${String(cause)}`, version); }
      if (!disposed) await refresh();
    })();
    const poll = setInterval(() => { void refresh(); }, 15_000);
    return () => { disposed = true; version++; clearInterval(poll); listeners.forEach(off => off()); };
  });
  return { subscribe: store.subscribe, refresh: () => refresh() };
}
