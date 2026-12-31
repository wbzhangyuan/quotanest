<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient, type AgentSourceStatus, type DesktopStatus } from "../../../packages/plugin-sdk/src/host";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import SourceLogo from "../../../packages/plugin-ui/src/SourceLogo.svelte";
  import { initialSnapshot } from "../../../packages/plugin-ui/src/lib/initial-snapshot";

  let {
    context,
    settings,
    saving,
    save,
  }: {
    context: PluginContext;
    settings: DesktopSettings;
    saving: boolean;
    save: (run: () => Promise<DesktopSettings>) => Promise<void>;
  } = $props();

  const client = createHostClient(untrack(() => context));
  let runtime = $state<DesktopStatus | null>(null);
  let refreshing = $state(false);
  let error = $state("");

  const disabledSet = $derived(new Set(settings.preferences.disabledAgents ?? []));
  const allSources = $derived<AgentSourceStatus[]>(runtime?.sources ?? []);
  const activeOrDisabled = $derived(
    allSources.filter(source => source.detected || disabledSet.has(source.vendor) || !source.enabled),
  );
  const undetected = $derived(
    allSources.filter(source => !source.detected && !disabledSet.has(source.vendor) && source.enabled),
  );

  function capabilityText(source: AgentSourceStatus): string {
    if (disabledSet.has(source.vendor) || !source.enabled) {
      return source.supportsQuota ? "已停用 · 支持套餐额度与本地 Token" : "已停用 · 支持本地 Token";
    }
    if (source.hasQuota && source.hasActivity) return "已检测到 · 自动查询套餐额度 + 本地 Token";
    if (source.hasQuota) return "已检测到 · 自动查询套餐额度";
    if (source.hasActivity) return source.supportsQuota ? "已检测到 · 本地 Token（登录后自动查额度）" : "已检测到 · 本地 Token 用量";
    return source.supportsQuota ? "已检测到 · 等待首轮采集" : "已检测到 · 等待本地会话日志";
  }

  function toggleSource(vendor: string) {
    const next = new Set(disabledSet);
    if (next.has(vendor)) next.delete(vendor);
    else next.add(vendor);
    void save(() => client.setDisabledAgents([...next].sort()));
  }

  async function redetect() {
    if (refreshing) return;
    refreshing = true;
    error = "";
    try {
      await client.refresh();
      runtime = await client.status();
    } catch (cause) {
      error = `重新检测失败：${String(cause)}`;
    } finally {
      refreshing = false;
    }
  }

  onMount(() => {
    const statuses = initialSnapshot<DesktopStatus>(next => { runtime = next; });
    let disposed = false;
    let off: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await client.onStatus(next => { if (!disposed) statuses.accept(next); });
        if (disposed) { stop(); return; }
        off = stop;
        await statuses.load(() => client.status(), cause => { if (!disposed) error = `读取来源列表失败：${String(cause)}`; });
      } catch (cause) {
        if (!disposed) error = `读取来源列表失败：${String(cause)}`;
      }
    })();
    return () => {
      disposed = true;
      statuses.dispose();
      off?.();
    };
  });
</script>

<section aria-label="AI 来源管理" data-setting="agent-sources">
  <div class="sources-head">
    <p class="introduction">
      自动检测本机已安装的主流 AI 编码 Agent；检测到即默认启用采集与套餐额度查询，可按需停用。
    </p>
    <button class="redetect" type="button" disabled={refreshing || saving} onclick={() => void redetect()}>
      {refreshing ? "检测中…" : "重新检测"}
    </button>
  </div>

  {#if error}
    <p class="error" role="alert">{error}</p>
  {/if}

  <div class="display-table popover-table" role="table" aria-label="已检测到或已停用的 AI 来源" aria-busy={saving || refreshing}>
    <div class="table-row table-head" role="row">
      <span role="columnheader">已检测来源（{activeOrDisabled.length}）</span>
      <span role="columnheader">启用</span>
    </div>
    {#if activeOrDisabled.length === 0}
      <div class="empty-row">暂未检测到已安装的 AI 编码 Agent，点击「重新检测」或在安装后自动识别。</div>
    {:else}
      {#each activeOrDisabled as source (source.vendor)}
        {@const enabled = !disabledSet.has(source.vendor)}
        <div class="table-row" role="row" data-setting={`source-${source.vendor}`}>
          <div class="source-cell" role="rowheader">
            <SourceLogo vendor={source.vendor} />
            <div class="item-label">
              <div class="title-line">
                <span id={`source-label-${source.vendor}`}>{source.displayName}</span>
                {#if source.hasQuota && enabled}
                  <span class="pill quota">额度</span>
                {/if}
                {#if source.hasActivity && enabled}
                  <span class="pill token">Token</span>
                {/if}
                {#if !enabled}
                  <span class="pill off">已停用</span>
                {/if}
              </div>
              <small>{capabilityText(source)}</small>
            </div>
          </div>
          <div class="toggle-cell" role="cell">
            <button
              class="switch"
              type="button"
              role="switch"
              disabled={saving}
              aria-checked={enabled}
              aria-labelledby={`source-label-${source.vendor}`}
              onclick={() => toggleSource(source.vendor)}
            ><span></span></button>
          </div>
        </div>
      {/each}
    {/if}
  </div>

  {#if undetected.length > 0}
    <details class="more-sources">
      <summary>其他内置支持的主流 Agent（未检测到 {undetected.length} 项）</summary>
      <p class="note">本机安装任意以下工具后，系统会在下一轮探测自动发现并启用，无需重启应用。</p>
      <div class="undetected-grid">
        {#each undetected as source (source.vendor)}
          <div class="undetected-card">
            <SourceLogo vendor={source.vendor} />
            <div class="undetected-info">
              <span class="name">{source.displayName}</span>
              <small>
                {source.vendor === "gemini-app"
                  ? "浏览器扩展桥接 · 5 小时与每周额度"
                  : source.vendor === "google-ai-ultra"
                    ? "Pi OAuth 只读 · 第三方独立月度共享池"
                    : source.supportsQuota
                      ? "支持套餐额度 + Token"
                      : "支持本地 Token"}
              </small>
            </div>
          </div>
        {/each}
      </div>
    </details>
  {/if}
</section>

<style>
  .sources-head { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; margin-bottom: 16px; }
  .introduction { margin: 0; font-size: 14px; line-height: 1.65; color: var(--fg-dim); }
  .redetect { flex: none; padding: 6px 14px; border-radius: 8px; border: 1px solid var(--rim); background: var(--surface); color: var(--fg); font-size: 13px; cursor: pointer; }
  .redetect:hover:not(:disabled) { border-color: var(--accent); color: var(--accent); }
  .redetect:disabled { opacity: 0.55; cursor: default; }
  .error { margin: 0 0 12px; color: var(--danger, #dc2626); font-size: 13px; }
  .display-table { margin-top: 8px; }
  .table-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 16px; min-height: 68px; border-bottom: 1px solid var(--line); }
  .table-head { min-height: 38px; color: var(--fg-dim); font-size: 13px; }
  .source-cell { display: flex; align-items: center; gap: 12px; min-width: 0; padding: 10px 0; }
  .item-label { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .title-line { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; font-size: 15px; font-weight: 500; color: var(--fg); }
  .item-label small { font-size: 12.5px; color: var(--fg-dim); }
  .pill { display: inline-flex; align-items: center; padding: 1px 7px; border-radius: 999px; font-size: 11px; font-weight: 600; }
  .pill.quota { background: color-mix(in srgb, #0ea5e9 14%, transparent); color: #0284c7; }
  .pill.token { background: color-mix(in srgb, #10b981 14%, transparent); color: #059669; }
  .pill.off { background: color-mix(in srgb, var(--fg-dim) 14%, transparent); color: var(--fg-dim); }
  .toggle-cell { display: flex; justify-content: flex-end; }
  .empty-row { padding: 20px 0; color: var(--fg-dim); font-size: 13.5px; border-bottom: 1px solid var(--line); }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); cursor: pointer; }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); transition: transform 120ms ease; }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  .switch:disabled { opacity: 0.5; cursor: default; }
  .more-sources { margin-top: 22px; }
  .more-sources summary { cursor: pointer; font-size: 13.5px; color: var(--fg-dim); user-select: none; }
  .note { margin: 10px 0 14px; font-size: 13px; color: var(--fg-dim); }
  .undetected-grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(195px, 1fr)); gap: 10px; }
  .undetected-card { display: flex; align-items: center; gap: 10px; padding: 10px 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--surface); }
  .undetected-info { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .undetected-info .name { font-size: 13.5px; font-weight: 500; color: var(--fg); }
  .undetected-info small { font-size: 11.5px; color: var(--fg-dim); }
</style>
