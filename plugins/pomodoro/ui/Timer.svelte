<script lang="ts">
  import { onMount, untrack } from "svelte";
  import CollapsibleSection from "./CollapsibleSection.svelte";
  import { countdownLabel, phaseSeconds } from "./lib/pomodoro";
  import { createPomodoroFeed } from "./lib/pomodoro-feed";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  let { context }: { context: PluginContext } = $props();
  const pomodoroAction = (action: PomodoroAction) => context.command("action", { action, compact: true });
  import type { PomodoroAction } from "$protocol/PomodoroAction";
  const feed = createPomodoroFeed(untrack(() => context));
  let now = $state(Date.now());
  let pending = $state(false);
  let actionError = $state("");
  const snapshot = $derived($feed.snapshot);
  const phase = $derived(snapshot?.phase ?? "focus");
  const remaining = $derived(Math.ceil((snapshot?.remainingMs ?? phaseSeconds(phase) * 1000) / 1000));
  const seconds = $derived(snapshot?.active ? Math.max(0, Math.min(remaining, Math.ceil((snapshot.active.deadline - now) / 1000))) : remaining);
  const running = $derived(snapshot?.active !== null && snapshot?.active !== undefined);
  const completed = $derived(snapshot?.completed ?? false);
  const phaseLabel = $derived(phase === "focus" ? "专注" : "休息");
  const label = $derived(countdownLabel(seconds));
  const busy = $derived(pending || $feed.loading || !snapshot);
  async function act(action: PomodoroAction) {
    if (busy) return;
    pending = true; actionError = "";
    try { await pomodoroAction(action); await feed.refresh(); now = Date.now(); }
    catch (cause) { actionError = String(cause); }
    finally { pending = false; }
  }
  async function retry() { pending = true; actionError = ""; try { await feed.refresh(); } finally { pending = false; } }
  onMount(() => { const timer = setInterval(() => now = Date.now(), 250); return () => clearInterval(timer); });
</script>

<CollapsibleSection id="pomodoro" title="番茄钟" icon="clock" badge={$feed.error || actionError ? "读取失败" : $feed.loading ? "读取中" : running ? `${phaseLabel}中` : completed ? "已完成" : remaining < phaseSeconds(phase) ? "已暂停" : "准备开始"} summary={`${phaseLabel} ${label}`}>
  <div class="pomodoro-layout">
    <div class="ring" role="progressbar" aria-label={`${phaseLabel}进度`} aria-valuemin={0} aria-valuemax={phaseSeconds(phase)} aria-valuenow={phaseSeconds(phase) - seconds}>
      <svg viewBox="0 0 120 120" aria-hidden="true"><circle class="track" cx="60" cy="60" r="52"/><circle class="fill" cx="60" cy="60" r="52" pathLength="100" stroke-dasharray="100" stroke-dashoffset={100 * (1 - seconds / phaseSeconds(phase))}/></svg>
      <div class="ring-label"><div class="timer" role="timer" aria-label={`${phaseLabel}剩余 ${label}`}>{label}</div><span>{phaseLabel}时间</span></div>
    </div>
    <div class="timer-actions">
      <p class="status" role="status">{completed ? `${phaseLabel}已完成${phase === "focus" ? "，休息一下吧" : "，准备下一段专注"}` : running ? `${phaseLabel}中，保持好节奏` : remaining < phaseSeconds(phase) ? "计时已暂停，准备好再继续" : "专注工作，保持高效"}</p>
      <div class="controls">
        <button class="primary" disabled={busy || running} aria-busy={pending} onclick={() => void act("start")}><span aria-hidden="true">▶</span>{pending ? "处理中…" : completed ? "重新开始" : remaining < phaseSeconds(phase) ? "继续" : "开始专注"}</button>
        <button class="icon-button" disabled={busy || !running} aria-label="暂停" title="暂停" onclick={() => void act("pause")}><span aria-hidden="true">Ⅱ</span></button>
        <button class="icon-button" disabled={busy} aria-label="重置" title="重置" onclick={() => void act("reset")}><span aria-hidden="true">■</span></button>
      </div>
      <div class="mode segmented-control" class:rest={phase === "break"} role="group" aria-label="番茄钟模式">
        <button type="button" aria-pressed={phase === "focus"} disabled={busy} onclick={() => void act("focus")}>专注 25 分钟</button>
        <button type="button" aria-pressed={phase === "break"} disabled={busy} onclick={() => void act("break")}>休息 5 分钟</button>
      </div>
    </div>
  </div>
  {#if actionError || $feed.error}<p class="error" role="alert">{actionError || $feed.error}<button disabled={pending} aria-busy={pending} onclick={() => void retry()}>{pending ? "正在读取…" : "重新读取"}</button></p>{/if}
</CollapsibleSection>

<style>
  .pomodoro-layout { display: grid; grid-template-columns: 96px minmax(0, 1fr); gap: 14px; align-items: center; margin-top: 10px; padding: 12px; border: 1px solid var(--popover-inset-line, var(--line)); border-radius: 11px; background: var(--popover-inset, var(--segment-bg)); }
  .ring { position: relative; width: 92px; height: 92px; margin: 0 auto; }
  .ring svg { display: block; width: 100%; height: 100%; transform: rotate(-90deg); fill: none; stroke-width: 7; }
  .track { stroke: var(--track); }
  .fill { stroke: var(--pomodoro-ring, var(--danger)); stroke-linecap: round; }
  .ring-label { position: absolute; inset: 0; display: flex; flex-direction: column; align-items: center; justify-content: center; font-size: 9.5px; color: var(--fg-dim); gap: 2px; }
  .timer { font-size: 20px; font-weight: 800; font-variant-numeric: tabular-nums; letter-spacing: -.5px; line-height: 1.05; color: var(--fg); }
  .timer-actions { min-width: 0; }
  .status { font-size: 11px; font-weight: 550; color: var(--fg-muted); min-height: 15px; margin: 0 0 8px; }
  .controls { display: flex; gap: 6px; margin-bottom: 8px; }
  .controls button { display: flex; align-items: center; justify-content: center; gap: 6px; border: 1px solid var(--popover-subtile-line, var(--line)); background: var(--popover-subtile, var(--surface)); color: var(--fg-muted); border-radius: 8px; height: 32px; padding: 0 11px; font-size: 12px; cursor: pointer; }
  .controls .primary { flex: 1; border-color: transparent; background: var(--accent-button); color: var(--accent-on-button); font-weight: 650; }
  .controls .icon-button { width: 32px; flex: none; padding: 0; font-size: 13px; }
  .mode.segmented-control { position: relative; isolation: isolate; display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); padding: 2px; border-radius: 8px; }
  .mode::before { content: ""; position: absolute; inset: 2px auto 2px 2px; width: calc(50% - 2px); border-radius: 6px; background: var(--segment-selected); box-shadow: 0 1px 2px rgb(15 23 42 / 0.08); transform: translateX(0); transition: transform 220ms cubic-bezier(.22, 1, .36, 1); }
  .mode.rest::before { transform: translateX(100%); }
  .mode.segmented-control > button[aria-pressed] { position: relative; z-index: 1; min-width: 0; padding: 5px 4px; font-size: 10.5px; font-weight: 600; background: transparent; box-shadow: none; transition: color 180ms ease; }
  :global(section[aria-label="番茄钟"] .section-icon) { color: var(--pomodoro-ring, var(--danger)); }
  :global(section[aria-label="番茄钟"] .badge) { color: var(--pomodoro-status, var(--token-cache-read)); background: var(--pomodoro-badge, var(--dot-ring)); }
  .error { color: var(--danger); font-size: 11px; margin: 8px 0 0; }
  button:disabled { opacity: .55; cursor: default; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (prefers-reduced-motion: reduce) { .mode::before, .mode.segmented-control > button[aria-pressed] { transition: none; } }
  @media (max-width: 390px) { .pomodoro-layout { grid-template-columns: 82px minmax(0, 1fr); gap: 10px; } .ring { width: 80px; height: 80px; } .timer { font-size: 17px; } }
</style>
