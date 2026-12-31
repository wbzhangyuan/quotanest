<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { initialSnapshot } from "../../../packages/plugin-ui/src/lib/initial-snapshot";
  import { ruleAccountName, ruleAccounts, ruleRowKeys } from "../../../packages/plugin-ui/src/lib/display-rules";
  import { ruleSaveQueue } from "../../../packages/plugin-ui/src/lib/rule-save-queue";
  import { quotaFetchSetting } from "../../../packages/plugin-ui/src/lib/settings-catalog";
  import { vendorName } from "../../../packages/plugin-ui/src/lib/view";
  import type { DesktopReport } from "$protocol/DesktopReport";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { DesktopStatus } from "$protocol/DesktopStatus";
  import type { DisplayRule } from "$protocol/DisplayRule";

  let { context, settings, saving, save, onSaved }: {
    context: PluginContext;
    settings: DesktopSettings;
    saving: boolean;
    save: (command: () => Promise<DesktopSettings>) => Promise<void>;
    onSaved: (next: DesktopSettings) => void;
  } = $props();

  const { onReport, onStatus, reportSnapshot, setDisplayRules, setQuotaFetchEnabled, status } = createHostClient(untrack(() => context));
  let snapshot = $state<DesktopReport | null>(null);
  let runtime = $state<DesktopStatus | null>(null);
  let draft = $state<DisplayRule[] | null>(null);
  let error = $state("");
  const busy = $derived(draft !== null);
  const effectiveRules = $derived(draft ?? settings.preferences.displayRules);
  const accounts = $derived(ruleAccounts(snapshot?.report.accounts ?? [], effectiveRules));
  const quotaVendors = $derived(new Set((snapshot?.report.quotas ?? []).map(quota => quota.vendor)));
  const quotaCapableVendors = $derived(new Set((runtime?.sources ?? []).filter(source => source.detected && source.enabled && source.hasQuota).map(source => source.vendor)));
  const vendors = $derived.by(() => {
    const values = new Set([
      ...(runtime?.runtime.agents ?? [])
        .filter(agent => agent.detected && (["codex", "claude", "antigravity"].includes(agent.vendor) || quotaVendors.has(agent.vendor) || quotaCapableVendors.has(agent.vendor)))
        .map(agent => agent.vendor),
      ...accounts.map(account => account.vendor),
      ...effectiveRules.map(rule => rule.vendor),
    ]);
    return [...values].sort();
  });
  const rows = $derived.by(() => {
    const values = new Map<string, { vendor: string; accountKey: string | null; email: string | null; rule: DisplayRule }>();
    for (const { vendor, accountKey } of ruleRowKeys(vendors, accounts, snapshot?.report.accounts ?? [])) {
      const email = accountKey === null ? null : (accounts.find(account => account.vendor === vendor && account.key === accountKey)?.email ?? null);
      const id = JSON.stringify([vendor, accountKey]);
      values.set(id, { vendor, accountKey, email, rule: defaults(vendor, accountKey, email) });
    }
    for (const rule of effectiveRules) {
      const id = JSON.stringify([rule.vendor, rule.accountKey]);
      const email = values.get(id)?.email ?? rule.email;
      values.set(id, { vendor: rule.vendor, accountKey: rule.accountKey, email, rule: { ...rule, email } });
    }
    return [...values.values()];
  });

  function accountName(row: { accountKey: string | null; email: string | null }): string {
    return row.accountKey === null ? "当前账号未知" : ruleAccountName({ key: row.accountKey, email: row.email });
  }
  function defaultFetchInterval(vendor: string): number {
    return vendor === "antigravity" ? 300 : 60;
  }
  function defaults(vendor: string, accountKey: string | null, email: string | null): DisplayRule {
    const item = settings.preferences.menuBarItems;
    const visible = vendor === "codex" ? item.codex : vendor === "claude" ? item.claude : false;
    return {
      vendor, accountKey, email, menuBar: visible, popover: true, textWarning: true,
      messagePush: settings.preferences.messagePushEnabled, warningPercent: settings.preferences.warningQuotaPercent,
      messagePushIntervalMinutes: null, quotaFetchIntervalSeconds: null,
    };
  }
  const saves = ruleSaveQueue({
    read: () => settings.preferences.displayRules,
    write: setDisplayRules,
    saved: next => onSaved(next),
    changed: next => { draft = next; },
    failed: cause => { error = `获取频率保存失败：${String(cause)}`; },
  });

  async function saveFetchInterval(rule: DisplayRule, input: HTMLInputElement) {
    const value = input.valueAsNumber;
    const savedValue = rule.quotaFetchIntervalSeconds ?? defaultFetchInterval(rule.vendor);
    if (!Number.isInteger(value) || value < 60 || value > 4294967295) {
      error = "获取频率请输入 60 至 4294967295 的整数，单位为秒。";
      input.value = String(savedValue);
      return;
    }
    if (value === savedValue) return;
    error = "";
    const ok = await saves.enqueue(defaults(rule.vendor, rule.accountKey, rule.email), { quotaFetchIntervalSeconds: value });
    if (!ok && document.activeElement !== input && input.valueAsNumber === value) {
      const current = effectiveRules.find(item => item.vendor === rule.vendor && item.accountKey === rule.accountKey)
        ?? defaults(rule.vendor, rule.accountKey, rule.email);
      input.value = String(current.quotaFetchIntervalSeconds ?? defaultFetchInterval(current.vendor));
    }
  }

  onMount(() => {
    const reports = initialSnapshot<DesktopReport | null>(next => { snapshot = next; });
    const statuses = initialSnapshot<DesktopStatus>(next => { runtime = next; });
    let disposed = false;
    const off: (() => void)[] = [];
    void (async () => {
      try { const stop = await onReport(reports.accept); if (disposed) stop(); else off.push(stop); }
      catch (cause) { if (!disposed) error = `订阅报告失败：${String(cause)}`; }
      try { const stop = await onStatus(statuses.accept); if (disposed) stop(); else off.push(stop); }
      catch (cause) { if (!disposed) error = `订阅状态失败：${String(cause)}`; }
      await Promise.all([reports.load(reportSnapshot), statuses.load(status)]);
    })();
    return () => { disposed = true; reports.dispose(); statuses.dispose(); off.forEach(stop => stop()); };
  });
</script>

<div class="quota-fetch-panel">
  <div class="display-table popover-table">
    <div class="table-row" data-setting="quota-fetch" aria-busy={saving}>
      <div class="item-label">
        <span id="quota-fetch-label">{quotaFetchSetting.label}</span>
        <small id="quota-fetch-help">{typeof settings.preferences.quotaFetchEnabled === "boolean" ? quotaFetchSetting.help : "更新 QuotaNest 后可调整套餐余额获取。"}</small>
      </div>
      <div class="toggle-cell">
        <button class="switch" type="button" role="switch"
          disabled={saving || typeof settings.preferences.quotaFetchEnabled !== "boolean"}
          aria-checked={settings.preferences.quotaFetchEnabled !== false}
          aria-labelledby="quota-fetch-label" aria-describedby="quota-fetch-help"
          onclick={() => void save(() => setQuotaFetchEnabled(settings.preferences.quotaFetchEnabled === false))}><span></span></button>
      </div>
    </div>
  </div>

  {#if settings.preferences.quotaFetchEnabled !== false}
    <section class="fetch-intervals" data-setting="rule-4" aria-label="额度获取频率" aria-busy={busy}>
      <div class="intervals-head">
        <h3>额度获取频率</h3>
        <p>默认 60 秒（Antigravity 默认 300 秒），保存后立即调整后台额度读取节奏；读取失败时会自动延后重试。</p>
      </div>
      {#if rows.length}
        <div class="display-table popover-table">
          {#each rows as row (JSON.stringify([row.vendor, row.accountKey]))}
            <div class="table-row">
              <div class="item-label">
                <span>{vendorName(runtime?.runtime.agents, row.vendor)}</span>
                {#if rows.filter(item => item.vendor === row.vendor).length > 1 || row.accountKey}
                  <small>{accountName(row)}</small>
                {/if}
              </div>
              <label class="interval-input" title="额度获取间隔，默认 60 秒。按回车或离开输入框自动保存。">
                <input type="number" min="60" max="4294967295" step="1" required inputmode="numeric"
                  value={row.rule.quotaFetchIntervalSeconds ?? defaultFetchInterval(row.vendor)}
                  aria-label={`${vendorName(runtime?.runtime.agents, row.vendor)} ${accountName(row)} 获取频率（秒）`}
                  onblur={event => void saveFetchInterval(row.rule, event.currentTarget)}
                  onkeydown={event => { if (event.key === "Enter") { event.preventDefault(); event.currentTarget.blur(); } }} />
                <span>秒</span>
              </label>
            </div>
          {/each}
        </div>
      {:else}
        <p class="note">暂无已检测到的可读取额度来源。</p>
      {/if}
    </section>
  {/if}

  {#if error}<p role="alert" class="error">{error}</p>{/if}
</div>

<style>
  .quota-fetch-panel { display: grid; gap: 14px; }
  .intervals-head h3 { margin: 0; font-size: 13px; font-weight: 650; color: var(--fg); }
  .intervals-head p { margin: 4px 0 8px; font-size: 12px; color: var(--fg-muted); }
  .interval-input { display: inline-flex; align-items: center; gap: 6px; color: var(--fg-dim); font-size: 12px; }
  .interval-input input { width: 88px; height: 30px; padding: 0 8px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); color: var(--fg); font: inherit; font-size: 13px; }
  .interval-input input:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .note { margin: 4px 0 0; font-size: 12px; color: var(--fg-muted); }
  .error { margin: 0; font-size: 12px; color: var(--danger); overflow-wrap: anywhere; }
</style>
