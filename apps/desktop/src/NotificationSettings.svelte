<script lang="ts">
  import { onMount } from "svelte";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { NotificationAccess } from "$protocol/NotificationAccess";
  import type { NotificationStatus } from "$protocol/NotificationStatus";
  import {
    notificationStatus,
    onNotificationStatus,
    sendTestNotification,
    setMessagePush,
    setMessagePushInterval,
    setNotificationPreferences,
  } from "./ipc";

  let { settings, saving, onsave }: {
    settings: DesktopSettings;
    saving: boolean;
    onsave: (command: () => Promise<DesktopSettings>) => Promise<void>;
  } = $props();

  let status = $state<NotificationStatus | null>(null);
  let loading = $state(true);
  let testing = $state(false);
  let requesting = $state(false);
  let feedback = $state("");
  let error = $state("");
  let intervalDraft = $state("5");

  const notifications = $derived(settings.preferences.notifications ?? { nativeEnabled: true, mutedPlugins: [] });

  $effect(() => {
    intervalDraft = String(settings.preferences.messagePushIntervalMinutes);
  });

  function accessBadge(access: NotificationAccess | undefined): { label: string; ok: boolean; warn: boolean } {
    switch (access) {
      case "authorized":
      case "provisional":
        return { label: "已授权", ok: true, warn: false };
      case "notDetermined":
        return { label: "未授权", ok: false, warn: true };
      case "denied":
        return { label: "系统已拒绝", ok: false, warn: true };
      default:
        return { label: "暂不支持", ok: false, warn: false };
    }
  }

  function formatTime(iso: string): string {
    const date = new Date(iso);
    if (Number.isNaN(date.getTime())) return iso;
    return date.toLocaleTimeString("zh-CN", { hour12: false, hour: "2-digit", minute: "2-digit", second: "2-digit" });
  }

  async function refresh(requestAccess = false) {
    if (requestAccess) requesting = true;
    else loading = true;
    error = "";
    try {
      status = await notificationStatus(requestAccess);
      if (requestAccess && (status.access === "authorized" || status.access === "provisional")) {
        feedback = "系统通知权限已开启";
      }
    } catch (cause) {
      error = `读取通知状态失败：${String(cause)}`;
    } finally {
      loading = false;
      requesting = false;
    }
  }

  async function saveInterval(input: HTMLInputElement) {
    const value = Number(input.value);
    const saved = settings.preferences.messagePushIntervalMinutes;
    if (!Number.isInteger(value) || value < 1 || value > 4294967295) {
      error = "默认推送冷却请输入 1 至 4294967295 的整数分钟。";
      input.value = String(saved);
      intervalDraft = String(saved);
      return;
    }
    if (value === saved) return;
    error = "";
    await onsave(() => setMessagePushInterval(value));
  }

  async function triggerTest() {
    if (testing) return;
    testing = true;
    error = "";
    feedback = "";
    try {
      const result = await sendTestNotification();
      if (result.delivered) {
        feedback = "测试通知已发送，请查看系统通知横幅。";
      } else {
        error = result.reason || "测试通知未能发送，请检查系统通知权限。";
      }
    } catch (cause) {
      error = `发送测试通知失败：${String(cause)}`;
    } finally {
      testing = false;
    }
  }

  onMount(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await onNotificationStatus(next => { if (!disposed) status = next; });
        if (disposed) { stop(); return; }
        off = stop;
      } catch {
        // 订阅失败时仍通过主动查询展示状态。
      }
      if (!disposed) await refresh(false);
    })();
    return () => { disposed = true; off?.(); };
  });

  const badge = $derived(accessBadge(status?.access));
</script>

<div class="notifications-host">
  <section class="settings-section" aria-labelledby="notif-global-heading">
    <div class="settings-meta">
      <h2 id="notif-global-heading">全局预警通知</h2>
      <p>QuotaNest 统一管理各功能插件的预警投递与冷却频控；关闭总开关后仅保留文字预警变色。</p>
    </div>
    <div class="settings-controls settings-table">
      <div class="settings-row" data-setting="notifications-enabled">
        <div>
          <span id="notif-enabled-label" class="row-title">启用预警通知</span>
          <p id="notif-enabled-help">开启后，已授权插件触发预警时将通过下方启用的通道提醒您。</p>
        </div>
        <button class="switch" type="button" role="switch" disabled={saving}
          aria-checked={settings.preferences.messagePushEnabled}
          aria-labelledby="notif-enabled-label" aria-describedby="notif-enabled-help"
          onclick={() => void onsave(() => setMessagePush(!settings.preferences.messagePushEnabled))}><span></span></button>
      </div>
      <div class="settings-row" data-setting="notifications-interval">
        <div>
          <label for="notif-interval-input" class="row-title">默认推送冷却</label>
          <p>同一项预警在冷却期内不会重复打扰，单条规则未单独设置时沿用此值。</p>
        </div>
        <div class="interval-box">
          <input id="notif-interval-input" type="number" min="1" max="4294967295" step="1" inputmode="numeric"
            disabled={saving} bind:value={intervalDraft}
            onblur={event => void saveInterval(event.currentTarget)}
            onkeydown={event => { if (event.key === "Enter") { event.preventDefault(); event.currentTarget.blur(); } }} />
          <span>分钟</span>
        </div>
      </div>
    </div>
  </section>

  <section class="settings-section" aria-labelledby="notif-channels-heading">
    <div class="settings-meta">
      <h2 id="notif-channels-heading">通知通道</h2>
      <p>已接入本机系统通知，后续扩展远程通道后，所有支持预警的插件将自动复用。</p>
    </div>
    <div class="settings-controls settings-table">
      <div class="settings-row channel-row" data-setting="notifications-native">
        <div>
          <div class="channel-title">
            <span id="notif-native-label" class="row-title">本机系统通知</span>
            {#if !loading}
              <span class="settings-badge" class:normal={badge.ok} class:warn={badge.warn}>{badge.label}</span>
            {/if}
          </div>
          <p id="notif-native-help">
            {#if status?.access === "denied"}
              系统通知权限已关闭，请在操作系统「设置 → 通知」中允许 QuotaNest 通知。
            {:else if status && !status.platformSupported}
              需从已安装的桌面应用包运行以启用系统通知横幅。
            {:else}
              通过操作系统通知中心弹出横幅与提示音。
            {/if}
          </p>
        </div>
        <div class="channel-actions">
          {#if status?.platformSupported && status.access === "notDetermined"}
            <button class="settings-button" type="button" disabled={requesting || testing}
              onclick={() => void refresh(true)}>{requesting ? "正在请求…" : "请求权限"}</button>
          {/if}
          <button class="settings-button" type="button" data-setting="notifications-test"
            disabled={testing || requesting}
            onclick={() => void triggerTest()}>{testing ? "正在发送…" : "发送测试通知"}</button>
          <button class="switch" type="button" role="switch" disabled={saving}
            aria-checked={notifications.nativeEnabled}
            aria-labelledby="notif-native-label" aria-describedby="notif-native-help"
            onclick={() => void onsave(() => setNotificationPreferences({ ...notifications, nativeEnabled: !notifications.nativeEnabled }))}><span></span></button>
        </div>
      </div>

      <div class="settings-row channel-row muted-channel">
        <div>
          <div class="channel-title">
            <span class="row-title">远程消息推送</span>
            <span class="settings-badge">规划中</span>
          </div>
          <p>Webhook、飞书、邮件与跨设备中继推送将统一在此配置，插件无需各自重复适配。</p>
        </div>
      </div>
    </div>
  </section>

  {#if feedback}<p class="feedback-ok" role="status">{feedback}</p>{/if}
  {#if error || status?.error}<p class="error" role="alert">{error || status?.error}</p>{/if}

  {#if status && status.recent.length > 0}
    <details class="recent-history">
      <summary>最近通知记录（{status.recent.length}）</summary>
      <ul>
        {#each status.recent as item (item.id)}
          <li>
            <span class="history-time">{formatTime(item.createdAt)}</span>
            <span class="history-source">{item.source}</span>
            <span class="history-title">{item.title}</span>
            <span class="settings-badge" class:normal={item.delivered}>{item.delivered ? "已送达" : item.reason ?? "未送达"}</span>
          </li>
        {/each}
      </ul>
    </details>
  {/if}
</div>

<style>
  .notifications-host { margin-bottom: 18px; }
  .row-title { font-size: 13px; font-weight: 600; color: var(--fg); }
  .channel-title { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .channel-row { flex-wrap: wrap; gap: 10px 14px; }
  .channel-actions { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .muted-channel { opacity: .78; }
  .interval-box { display: flex; align-items: center; gap: 6px; color: var(--fg-muted); font-size: 12px; }
  .interval-box input { width: 88px; height: 30px; padding: 0 8px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); color: var(--fg); font: inherit; font-size: 13px; }
  .settings-badge.warn { background: color-mix(in srgb, var(--danger) 14%, transparent); color: var(--danger); }
  .feedback-ok { margin: 8px 0 0; font-size: 12px; color: var(--settings-ok-fg); }
  .error { margin: 8px 0 0; font-size: 12px; color: var(--danger); overflow-wrap: anywhere; }
  .recent-history { margin-top: 10px; border: 1px solid var(--line); border-radius: 8px; background: var(--surface); padding: 8px 12px; font-size: 12px; color: var(--fg-muted); }
  .recent-history summary { cursor: pointer; font-weight: 550; }
  .recent-history ul { list-style: none; margin: 8px 0 0; padding: 0; display: grid; gap: 6px; }
  .recent-history li { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; padding-top: 6px; border-top: 1px solid var(--line); }
  .history-time { font-variant-numeric: tabular-nums; color: var(--fg-dim); }
  .history-source { padding: 1px 6px; border-radius: 4px; background: var(--bg); font-family: ui-monospace, monospace; font-size: 11px; }
  .history-title { flex: 1; min-width: 140px; color: var(--fg); overflow-wrap: anywhere; }
</style>
