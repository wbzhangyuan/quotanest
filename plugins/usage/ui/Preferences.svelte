<script lang="ts">
  import { untrack, onMount } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient, type AgentSourceStatus, type DesktopReport, type DesktopStatus } from "../../../packages/plugin-sdk/src/host";
  import SettingsFrame from "../../../packages/plugin-ui/src/SettingsFrame.svelte";
  import {
    claudePopoverMode,
    claudePopoverModes,
    dashboardItems,
    isDashboardVendorVisible,
    isPopoverVendorVisible,
    popoverItems,
    withClaudePopoverMode,
  } from "../../../packages/plugin-ui/src/lib/popover-display";
  let { context }: { context: PluginContext } = $props();
  const client = createHostClient(untrack(() => context));
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { MenuBarQuotaPeriod } from "$protocol/MenuBarQuotaPeriod";
  import type { MenuBarQuotaPeriods } from "$protocol/MenuBarQuotaPeriods";
  import MenuBarPeriodPicker from "../../../packages/plugin-ui/src/MenuBarPeriodPicker.svelte";
  import DisplayAlertSettings from "./DisplayAlertSettings.svelte";
  import AgentSourcesSettings from "./AgentSourcesSettings.svelte";
  import QuotaFetchSettings from "./QuotaFetchSettings.svelte";
  import { summaryItems as items, popoverUsageItems, dashboardToolItems } from "../../../packages/plugin-ui/src/lib/settings-catalog";

  let report = $state<DesktopReport | null>(null);
  let runtime = $state<DesktopStatus | null>(null);
  const legacyVendors = new Set(["codex", "claude", "antigravity"]);

  const dynamicDetectedSources = $derived<AgentSourceStatus[]>(
    (runtime?.sources ?? []).filter(source => source.detected && source.enabled && !legacyVendors.has(source.vendor)),
  );

  onMount(() => {
    let disposed = false;
    const unsubs: (() => void)[] = [];
    const page = context.contribution.page;

    if (page === "menu") {
      let revision = 0;
      void (async () => {
        try {
          const stop = await client.onReport(next => { if (!disposed) { revision++; report = next; } });
          if (disposed) { stop(); return; }
          unsubs.push(stop);
          const version = revision;
          const next = await client.reportSnapshot();
          if (!disposed && version === revision) report = next;
        } catch (cause) { if (!disposed) reportError = String(cause); }
      })();
    }

    if (page === "dashboard" || page === "popover") {
      void (async () => {
        try {
          const stop = await client.onStatus(next => { if (!disposed) runtime = next; });
          if (disposed) { stop(); return; }
          unsubs.push(stop);
          const next = await client.status();
          if (!disposed) runtime = next;
        } catch {
          // 读取失败时退回基础三项，不阻断页面。
        }
      })();
    }

    return () => {
      disposed = true;
      for (const stop of unsubs) stop();
    };
  });

  let reportError = $state("");
  function quotaPeriod(settings: DesktopSettings, vendor: keyof MenuBarQuotaPeriods): MenuBarQuotaPeriod {
    const { menuBarQuotaPeriods, menuBarQuotaPeriod } = settings.preferences;
    return menuBarQuotaPeriods?.[vendor] ?? (vendor === "antigravity" ? "fiveHour" : menuBarQuotaPeriod);
  }
</script>
<SettingsFrame {context}>
 {#snippet children(settings,saving,save)}
  {@const disabled = saving || !settings.menuBarSupported}
  {#if context.contribution.page === "sources"}
    <AgentSourcesSettings {context} {settings} {saving} {save} />
  {:else if context.contribution.page === "quota-fetch"}
    <QuotaFetchSettings {context} {settings} {saving} {save} onSaved={next => { void save(async () => next); }} />
  {:else if context.contribution.page === "notifications" || context.contribution.page === "display"}<DisplayAlertSettings {context} {settings} onSaved={next => { void save(async () => next); }}/>
  {:else if context.contribution.page === "menu"}<section aria-label="菜单栏显示内容">
          <p class="introduction">选择在菜单栏显示的内容</p>
          <div class="display-table" role="table" aria-label="菜单栏显示内容" aria-describedby="period-help items-help" aria-busy={saving}>
            <div class="table-row table-head" role="row">
              <span role="columnheader">显示内容</span><span role="columnheader">额度周期</span><span role="columnheader">显示</span>
            </div>
            {#each items as item}
              <div class="table-row" role="row" data-setting={`menu-${item.key}`}>
                <div class="item-label" role="rowheader"><span id={`item-${item.key}`}>{item.label}</span>{#if item.key === "claudeFable"}<small>独立周额度</small>{/if}</div>
                <div role="cell">
                  {#if item.vendor}
                    {@const vendor = item.vendor}
                    <MenuBarPeriodPicker {vendor} label={item.label} options={report?.menuBarQuotaOptions[vendor] ?? []} preferred={quotaPeriod(settings,vendor)} {disabled} onchange={period => { if (report?.menuBarQuotaOptions[vendor]?.includes(period)) void save(() => client.setMenuBarQuotaPeriod(vendor,period)); }} />
                  {:else}<span class="fixed-period">{item.key === "claudeFable" ? "整周" : "—"}</span>{/if}
                </div>
                <div class="toggle-cell" role="cell">
                  <button class="switch" type="button" role="switch" disabled={disabled} aria-checked={settings.preferences.menuBarItems[item.key]}
                    aria-labelledby={`item-${item.key}`} onclick={() => void save(() => client.setMenuBarItems({ ...settings.preferences.menuBarItems, [item.key]: !settings.preferences.menuBarItems[item.key] }))}><span></span></button>
                </div>
              </div>
            {/each}
          </div>
          <details class="display-rules"><summary>显示规则</summary>
          <p class="note" id="period-help">可选周期取决于当前账号已获取的额度，Claude Fable 固定显示独立周额度。<br />仅有一种周期时显示该周期；额度信息未就绪时请等待更新。</p>
          <p class="note" id="items-help">今日 Token 汇总已开启的 Codex、Claude、Antigravity 及其余已启用的本机 Agent；Fable 单独显示额度。<br />隐藏项不占空间，全部关闭时显示 QuotaNest 图标。</p>
          </details>
</section>
  {:else if context.contribution.page === "dashboard"}<section aria-label="主界面显示设置">
          <p class="introduction">选择在主界面中显示的 AI 工具用量与额度</p>
          <div class="display-table popover-table" role="table" aria-label="主界面显示内容" aria-describedby="dashboard-help" aria-busy={saving}>
            <div class="table-row table-head" role="row"><span role="columnheader">工具</span><span role="columnheader">显示</span></div>
            {#each dashboardToolItems as item}
              {@const current = dashboardItems(settings.preferences)}
              <div class="table-row" role="row" data-setting={`dashboard-${item.key}`}>
                <div class="item-label" role="rowheader"><span id={`dashboard-item-${item.key}`}>{item.label}</span><small>{item.help}</small></div>
                <div class="toggle-cell" role="cell">
                  <button class="switch" type="button" role="switch" disabled={saving} aria-checked={Boolean(current[item.key])}
                    aria-labelledby={`dashboard-item-${item.key}`} onclick={() => void save(() => client.setDashboardItems({ ...current, [item.key]: !current[item.key] }))}><span></span></button>
                </div>
              </div>
            {/each}
            {#each dynamicDetectedSources as source (source.vendor)}
              {@const current = dashboardItems(settings.preferences)}
              {@const checked = isDashboardVendorVisible(source.vendor, current)}
              <div class="table-row" role="row" data-setting={`dashboard-${source.vendor}`}>
                <div class="item-label" role="rowheader"><span id={`dashboard-item-${source.vendor}`}>{source.displayName}</span><small>主界面显示 {source.displayName} 的{source.hasQuota ? "额度与 " : ""}Token 用量</small></div>
                <div class="toggle-cell" role="cell">
                  <button class="switch" type="button" role="switch" disabled={saving} aria-checked={checked}
                    aria-labelledby={`dashboard-item-${source.vendor}`} onclick={() => void save(() => client.setDashboardItems({ ...current, vendors: { ...current.vendors, [source.vendor]: !checked } }))}><span></span></button>
                </div>
              </div>
            {/each}
          </div>
          <p class="note" id="dashboard-help">仅控制在主界面中显示哪些 AI 工具的额度、图表与明细。<br />关闭后后台仍继续采集并保留历史记录，随时可重新开启。</p>
</section>
  {:else}<section aria-label="弹窗显示设置">          <div class="display-table popover-table" role="table" aria-label="弹窗显示内容" aria-describedby="popover-help" aria-busy={saving}>
            <div class="table-row table-head" role="row"><span role="columnheader">显示内容</span><span role="columnheader">显示</span></div>
            {#each popoverUsageItems as item}
              {@const current = popoverItems(settings.preferences)}
              <div class="table-row" role="row" data-setting={`popover-${item.key}`}>
                <div class="item-label" role="rowheader"><span id={`popover-item-${item.key}`}>{item.label}</span>{#if item.help}<small>{item.help}</small>{/if}</div>
                <div class="toggle-cell" role="cell">
                  {#if item.key === "claude"}
                    {@const mode = claudePopoverMode(current)}
                    <div class="claude-mode segmented-control" role="group" aria-labelledby={`popover-item-${item.key}`}>
                      {#each claudePopoverModes as option}
                        <button type="button" disabled={saving} aria-pressed={mode === option.id}
                          onclick={() => { if (mode !== option.id) void save(() => client.setPopoverItems(withClaudePopoverMode(current, option.id))); }}>{option.label}</button>
                      {/each}
                    </div>
                  {:else}
                    <button class="switch" type="button" role="switch" disabled={saving} aria-checked={Boolean(current[item.key])}
                      aria-labelledby={`popover-item-${item.key}`} onclick={() => void save(() => client.setPopoverItems({ ...current, [item.key]: !current[item.key] }))}><span></span></button>
                  {/if}
                </div>
              </div>
            {/each}
            {#each dynamicDetectedSources as source (source.vendor)}
              {@const current = popoverItems(settings.preferences)}
              {@const checked = isPopoverVendorVisible(source.vendor, current)}
              <div class="table-row" role="row" data-setting={`popover-${source.vendor}`}>
                <div class="item-label" role="rowheader"><span id={`popover-item-${source.vendor}`}>{source.displayName}</span><small>{source.hasQuota ? "弹窗显示套餐额度与 Token 用量" : "纳入弹窗 Token 用量与历史柱图"}</small></div>
                <div class="toggle-cell" role="cell">
                  <button class="switch" type="button" role="switch" disabled={saving} aria-checked={checked}
                    aria-labelledby={`popover-item-${source.vendor}`} onclick={() => void save(() => client.setPopoverItems({ ...current, vendors: { ...current.vendors, [source.vendor]: !checked } }))}><span></span></button>
                </div>
              </div>
            {/each}
          </div>
          <p class="note" id="popover-help">已检测到的各 AI 来源可独立控制弹窗卡片与用量统计；Claude 可选择是否包含 Fable 独立周额度。<br />Token 用量控制用量数字与图表。额度窗口保持完整显示。</p>
</section>{/if}
 {/snippet}
</SettingsFrame>
{#if reportError}<p role="alert">{reportError}</p>{/if}
<style>
 p { font-size: 14px; line-height: 1.65; color: var(--fg-dim); }
  .table-row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(110px, 1fr) 42px; align-items: center; gap: 16px; min-height: 72px; border-bottom: 1px solid var(--line); }
  .table-head { min-height: 40px; color: var(--fg-dim); font-size: 13px; }
  .table-head span:last-child { text-align: center; }
  .table-head span:nth-child(2) { padding-left: 0; }
  .item-label { display: flex; flex-direction: column; align-items: flex-start; gap: 4px; font-size: 16px; padding: 10px 0; }
  small { font-size: 13px; color: var(--fg-dim); }
  .toggle-cell { display: flex; justify-content: flex-end; }
  .introduction { margin: 0 0 20px; }
  .fixed-period { color: var(--fg-dim); }
  .display-rules { margin-top: 24px; color: var(--fg-dim); }
  .display-rules summary { cursor: pointer; font-size: 14px; }
  .display-rules summary:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .note { margin-top: 17px; }
  .popover-table { margin-top: 20px; }
  .popover-table :global(.table-row) { grid-template-columns: minmax(0, 1fr) auto; }
  .popover-table .table-head span:last-child { text-align: right; }
  .claude-mode { flex-shrink: 0; }
  .claude-mode button { padding: 6px 12px; font-size: 13px; white-space: nowrap; }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); transition: transform 120ms ease; }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  button:disabled { cursor: default; opacity: 0.5; }

  @media (prefers-reduced-motion: reduce) { .switch span { transition: none; } }
</style>
