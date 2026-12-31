<script lang="ts">
  import Icon from "./Icon.svelte";
  // 业务命令与错误反馈由 Popover 统一管理，设置入口位于头部。
  let { pushEnabled, settingsReady, started, busy, pending = null, onMain, onRefresh, onToggle, onQuit }: {
    pushEnabled: boolean; settingsReady: boolean; started: boolean; busy: boolean; pending?: string | null;
    onMain: () => void; onRefresh: () => void; onToggle: () => void; onQuit: () => void;
  } = $props();
</script>

<footer aria-busy={busy}>
  <button onclick={onMain} disabled={busy} aria-busy={pending === "打开主界面"}><Icon name="menubar" size={15}/><span>{pending === "打开主界面" ? "正在打开…" : "打开主界面"}</span></button>
  <button onclick={onRefresh} disabled={busy || !started} aria-busy={pending === "立即刷新"}><span class:pending={pending === "立即刷新"}><Icon name="refresh" size={15}/></span><span>{pending === "立即刷新" ? "正在刷新…" : "立即刷新"}</span></button>
  <button onclick={onToggle} disabled={busy || !settingsReady} aria-pressed={pushEnabled} aria-busy={pending === "预警推送"} title="开启或暂停 QuotaNest 全局预警通知"><Icon name="bell" size={15}/><span>{pending === "预警推送" ? "正在保存…" : pushEnabled ? "暂停预警通知" : "启用预警通知"}</span></button>
  <button onclick={onQuit} disabled={busy} aria-label="退出 QuotaNest"><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M7 5a9 9 0 1 0 10 0 M12 2v10"/></svg><span>{pending === "退出" ? "正在退出…" : "退出"}</span></button>
</footer>

<style>
  footer { display: grid; grid-template-columns: 1.05fr 0.95fr 1.28fr 0.72fr; margin: 0; padding: 7px 6px; flex: none; border-top: 1px solid var(--popover-card-line, var(--line)); background: var(--popover-card, var(--surface)); }
  button { position: relative; display: flex; align-items: center; justify-content: center; gap: 5px; min-width: 0; min-height: 30px; padding: 3px 5px; border: 0; border-radius: 6px; background: transparent; color: var(--fg); font-size: 11.5px; font-weight: 500; }
  button + button::before { content: ""; position: absolute; left: 0; top: 6px; bottom: 6px; width: 1px; background: var(--popover-card-line, var(--line)); }
  button:hover:not(:disabled) { background: var(--hover); }
  button:active:not(:disabled) { background: var(--active); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
  button:disabled { cursor: default; opacity: .4; }
  button span { display: flex; }
  button > span:last-child { white-space: nowrap; }
  .pending { animation: spin .8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .pending { animation: none; } }
  @media (max-width: 410px) { button { flex-direction: column; gap: 3px; font-size: 10px; } }
</style>
