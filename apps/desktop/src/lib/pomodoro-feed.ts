import { writable } from "svelte/store";
import * as ipc from "../ipc";
import type { PomodoroSnapshot } from "$protocol/PomodoroSnapshot";

// 各窗口从同一个原生计时器读取，事件优先于初始响应。
export function createPomodoroFeed() {
  let refresh = async () => {};
  const store = writable<{ snapshot: PomodoroSnapshot | null; loading: boolean; error: string }>({ snapshot: null, loading: true, error: "" }, set => {
    let disposed = false;
    let version = 0;
    let current: PomodoroSnapshot | null = null;
    const listeners: (() => void)[] = [];
    const keep = (off: () => void) => disposed ? off() : listeners.push(off);
    const accept = (snapshot: PomodoroSnapshot) => { if (!disposed) { current = snapshot; set({ snapshot, loading: false, error: "" }); } };
    refresh = async () => {
      const requested = ++version;
      try { const snapshot = await ipc.pomodoroSnapshot(); if (requested === version) accept(snapshot); }
      catch (cause) { if (!disposed && requested === version) set({ snapshot: current, loading: false, error: String(cause) }); }
    };
    void (async () => {
      try {
        keep(await ipc.onPomodoro(snapshot => { version++; accept(snapshot); }));
        keep(await ipc.onPomodoroError(error => { if (!disposed) { version++; set({ snapshot: current, loading: false, error }); } }));
        keep(await ipc.onWindowFocus(() => { void refresh(); }));
      } catch (cause) { if (!disposed) set({ snapshot: current, loading: false, error: `订阅计时状态失败：${String(cause)}` }); }
      if (!disposed) await refresh();
    })();
    const poll = setInterval(() => { void refresh(); }, 15_000);
    return () => { disposed = true; clearInterval(poll); listeners.forEach(off => off()); };
  });
  return { subscribe: store.subscribe, refresh: () => refresh() };
}
