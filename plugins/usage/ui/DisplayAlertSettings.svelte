<script lang="ts">
  import { untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient, type NotificationStatus } from "../../../packages/plugin-sdk/src/host";
  import { ruleSaveQueue } from "../../../packages/plugin-ui/src/lib/rule-save-queue";
  import { initialSnapshot } from "../../../packages/plugin-ui/src/lib/initial-snapshot";
  import { onMount } from "svelte";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import ChoicePicker from "../../../packages/plugin-ui/src/ChoicePicker.svelte";
  import type { DisplayRule } from "$protocol/DisplayRule";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { DesktopReport } from "$protocol/DesktopReport";
  import type { DesktopStatus } from "$protocol/DesktopStatus";

  import { ruleAccountName, ruleAccounts, ruleRowKeys } from "../../../packages/plugin-ui/src/lib/display-rules";
  import { vendorName } from "../../../packages/plugin-ui/src/lib/view";

  let { context, settings, onSaved }: { context: PluginContext; settings: DesktopSettings; onSaved: (next: DesktopSettings) => void } = $props();
  const { notificationStatus, onNotificationStatus, onReport, onStatus, reportSnapshot, sendNotification, setDisplayRules, status } = createHostClient(untrack(() => context));
  let snapshot = $state<DesktopReport | null>(null);
  let runtime = $state<DesktopStatus | null>(null);
  let notifStatus = $state<NotificationStatus | null>(null);
  let vendorFilter = $state("all");
  let deviceFilter = $state("all");
  let search = $state("");
  let draft = $state<DisplayRule[] | null>(null);
  let testingRow = $state<string | null>(null);
  const busy = $derived(draft !== null);
  const effectiveRules = $derived(draft ?? settings.preferences.displayRules);
  let error = $state("");
  let notice = $state("");
  const switches = [
    { field: "textWarning", label: "文字预警变色" },
    { field: "messagePush", label: "预警通知" },
  ] as const;

  const numberFields = [
    { field: "warningPercent", label: "预警阈值", unit: "%", min: 1, max: 99, title: "剩余额度不高于该百分比时预警；按回车或离开输入框自动保存。" },
    { field: "messagePushIntervalMinutes", label: "推送频率", unit: "分钟", min: 1, max: 4294967295, title: "按回车或离开输入框自动保存推送频率。" },
  ] as const;
  const localName = $derived(runtime?.serverName || "本机设备");
  // 账号只来自报告里的当前账号与已保存规则；仓库不记录用量归属，没配过规则的历史账号不列出。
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
      // 保存时带上账号当下的邮箱，账号离开报告后仍认得出来。
      const email = values.get(id)?.email ?? rule.email;
      values.set(id, { vendor: rule.vendor, accountKey: rule.accountKey, email, rule: { ...rule, email } });
    }
    return [...values.values()];
  });
  const filtered = $derived(rows.filter(row =>
    (vendorFilter === "all" || row.vendor === vendorFilter) &&
    (deviceFilter === "all" || deviceFilter === "local") &&
    `${vendorName(runtime?.runtime.agents, row.vendor)} ${accountName(row)} ${localName}`.toLowerCase().includes(search.trim().toLowerCase())
  ));

  function accountName(row: { accountKey: string | null; email: string | null }): string {
    return row.accountKey === null ? "当前账号未知" : ruleAccountName({ key: row.accountKey, email: row.email });
  }
  function defaults(vendor: string, accountKey: string | null, email: string | null): DisplayRule {
    const item = settings.preferences.menuBarItems;
    const visible = vendor === "codex" ? item.codex : vendor === "claude" ? item.claude : false;
    return { vendor, accountKey, email, menuBar: visible, popover: true, textWarning: true, messagePush: settings.preferences.messagePushEnabled, warningPercent: settings.preferences.warningQuotaPercent, messagePushIntervalMinutes: null, quotaFetchIntervalSeconds: null };
  }
  const saves = ruleSaveQueue({
    read: () => settings.preferences.displayRules,
    write: setDisplayRules,
    saved: next => onSaved(next),
    changed: next => { draft = next; if (next === null && !error) notice = "规则已保存"; },
    failed: cause => { error = `规则保存失败：${String(cause)}`; notice = ""; },
  });
  function savePatch(rule: DisplayRule, patch: Parameters<typeof saves.enqueue>[1]) {
    if (!busy) error = "";
    notice = "";
    return saves.enqueue(defaults(rule.vendor, rule.accountKey, rule.email), patch);
  }
  function toggle(rule: DisplayRule, field: "textWarning" | "messagePush") {
    void savePatch(rule, { [field]: !rule[field] });
  }
  function interval(rule: DisplayRule): number {
    return rule.messagePushIntervalMinutes ?? settings.preferences.messagePushIntervalMinutes;
  }
  async function saveNumber(rule: DisplayRule, input: HTMLInputElement, field: "warningPercent" | "messagePushIntervalMinutes") {
    const value = input.valueAsNumber;
    const savedValue = field === "warningPercent" ? rule.warningPercent : interval(rule);
    const maximum = field === "warningPercent" ? 99 : 4294967295;
    if (!Number.isInteger(value) || value < 1 || value > maximum) {
      error = field === "warningPercent" ? "预警阈值请输入 1 至 99 的整数。" : "推送频率请输入 1 至 4294967295 的整数，单位为分钟。";
      notice = "";
      input.value = String(savedValue);
      return;
    }
    if (value === savedValue) return;
    const saved = await savePatch(rule, { [field]: value });
    // 新输入仍在编辑时不覆盖其草稿，失焦的失败项恢复最近成功值。
    if (!saved && document.activeElement !== input && input.valueAsNumber === value) {
      const current = effectiveRules.find(item => item.vendor === rule.vendor && item.accountKey === rule.accountKey)
        ?? defaults(rule.vendor, rule.accountKey, rule.email);
      input.value = String(field === "warningPercent" ? current.warningPercent : interval(current));
    }
  }
  async function testRuleNotification(row: { vendor: string; accountKey: string | null; email: string | null; rule: DisplayRule }) {
    const rowId = JSON.stringify([row.vendor, row.accountKey]);
    if (testingRow) return;
    testingRow = rowId;
    error = "";
    notice = "";
    try {
      const label = vendorName(runtime?.runtime.agents, row.vendor);
      const result = await sendNotification({
        title: `${label} 额度预警测试`,
        body: `当剩余额度不高于 ${row.rule.warningPercent}% 时，将通过 QuotaNest 通知系统提醒您。`,
        severity: "warning",
        dedupeKey: null,
        cooldownMinutes: null,
      });
      if (result.delivered) {
        notice = `${label} 测试预警已通过宿主通知系统发送`;
      } else {
        error = result.reason || `${label} 测试预警未能发送`;
      }
    } catch (cause) {
      error = `调用宿主通知失败：${String(cause)}`;
    } finally {
      testingRow = null;
    }
  }
  const hostNotice = $derived.by(() => {
    if (!notifStatus) return "";
    if (!notifStatus.enabled) return "宿主「启用预警通知」总开关已关闭，开启上方总开关后下方规则才会弹出系统通知。";
    if (!notifStatus.nativeEnabled) return "宿主「本机系统通知」通道已关闭，开启上方通道后将弹出提醒。";
    if (notifStatus.access === "denied") return "操作系统已拒绝 QuotaNest 通知权限，请在系统设置中重新允许。";
    if (notifStatus.access === "notDetermined" && notifStatus.platformSupported) return "尚未授予系统通知权限，可在上方点击「请求权限」或「发送测试通知」。";
    return "";
  });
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
      try { const stop = await onNotificationStatus(next => { if (!disposed) notifStatus = next; }); if (disposed) stop(); else off.push(stop); }
      catch { /* 旧宿主或权限不可用时仍可编辑规则。 */ }
      await Promise.all([
        reports.load(reportSnapshot),
        statuses.load(status),
        notificationStatus().then(next => { if (!disposed) notifStatus = next; }).catch(() => {}),
      ]);
    })();
    return () => { disposed = true; reports.dispose(); statuses.dispose(); off.forEach(stop => stop()); };
  });
</script>

<div class="rules-page">
  {#if hostNotice}<p class="host-notice" role="status">{hostNotice}</p>{/if}
  <div class="toolbar" aria-label="筛选预警规则">
    <div class="select-field"><ChoicePicker compact id="rules-model" label="筛选模型" value={vendorFilter} options={[{ value: "all", label: "全部模型" }, ...vendors.map(vendor => ({ value: vendor, label: vendorName(runtime?.runtime.agents, vendor) }))]} onchange={value => { if (value) vendorFilter = value; }}/></div>
    <div class="select-field device-filter"><ChoicePicker compact id="rules-device" label="筛选设备" value={deviceFilter} options={[{ value: "all", label: "全部设备" }, { value: "local", label: localName }]} onchange={value => { if (value) deviceFilter = value; }}/></div>
    <label class="search-field"><Icon name="search" size={19} /><input type="search" placeholder="搜索模型、账号或设备…" aria-label="搜索规则" bind:value={search} /></label>
  </div>
  <div class="rule-list" aria-label="预警推送规则" aria-busy={busy}>
    {#each filtered as row (JSON.stringify([row.vendor,row.accountKey]))}
      {@const rowId = JSON.stringify([row.vendor, row.accountKey])}
      <section class="rule-card" aria-label={`${vendorName(runtime?.runtime.agents, row.vendor)} ${accountName(row)} 预警规则`}>
        <header class="rule-header">
          <div class="source-icon" class:codex={row.vendor === "codex"} class:claude={row.vendor === "claude"} class:antigravity={row.vendor === "antigravity"} aria-hidden="true">{vendorName(runtime?.runtime.agents, row.vendor).slice(0, 1)}</div>
          <div class="source-copy">
            <h4>{vendorName(runtime?.runtime.agents, row.vendor)}</h4>
            <p class="device"><Icon name="computer" size={15} /><span title={localName}>{localName}</span></p>
            {#if rows.filter(item => item.vendor === row.vendor).length > 1}<p class="account-name">{accountName(row)}</p>{/if}
          </div>
          <span class="state-badge" class:enabled={row.rule.textWarning} aria-label={`文字预警${row.rule.textWarning ? "已启用" : "未启用"}`}><span aria-hidden="true"></span>{row.rule.textWarning ? "已启用" : "未启用"}</span>
          <button class="test-rule-button" type="button" disabled={testingRow !== null}
            onclick={() => void testRuleNotification(row)}>{testingRow === rowId ? "正在发送…" : "测试预警"}</button>
        </header>
        <div class="rule-controls">
          {#each switches as { field, label }, index}
            <div class="rule-control" data-setting={`rule-${index}`}>
              <span class="control-label">{label}</span>
              <button class="switch" class:on={row.rule[field]} role="switch" aria-label={`${vendorName(runtime?.runtime.agents,row.vendor)} ${accountName(row)} ${label}`} aria-checked={row.rule[field]} onclick={() => toggle(row.rule, field)}><span></span></button>
            </div>
          {/each}
          {#each numberFields as config, index}
            <div class="rule-control" data-setting={`rule-${index + 2}`}>
              <span class="control-label">{config.label}</span>
              <label class="threshold" title={config.title}>
                <input type="number" min={config.min} max={config.max} step="1" required inputmode="numeric"
                  value={config.field === "warningPercent" ? row.rule.warningPercent : interval(row.rule)}
                  aria-label={`${vendorName(runtime?.runtime.agents,row.vendor)} ${accountName(row)} ${config.label}${config.field === "warningPercent" ? "" : `（${config.unit}）`}`}
                  onblur={event => void saveNumber(row.rule, event.currentTarget, config.field)}
                  onkeydown={event => { if (event.key === "Enter") { event.preventDefault(); event.currentTarget.blur(); } }} /><span>{config.unit}</span>
              </label>
            </div>
          {/each}
        </div>
      </section>
    {:else}<p class="empty">暂无匹配的本机账号或规则</p>{/each}
  </div>
  {#if busy || notice}<p role="status" class="notice">{busy ? "正在保存规则…" : notice}</p>{/if}
  {#if error}<p role="alert" class="error">{error}</p>{/if}
  <div class="explainer"><strong>AI 额度预警规则</strong><p>每条规则针对本机的一个模型账号。文字预警按当前账号立即生效；历史账号再次使用时也会应用已保存的规则；没有配过规则的历史账号不在表中。</p><p>预警通知由 QuotaNest 系统通知能力统一投递，并受上方全局开关与冷却期控制；额度获取频率请在「AI 额度与用量 → 套餐余额」中调整。</p></div>
</div>

<style>
  .rules-page { --enabled-fg: #23854d; --enabled-bg: #e5f7eb; container-type: inline-size; display: grid; gap: 16px; padding-top: 22px; }
  .toolbar, .rule-card { border: 1px solid var(--line); border-radius: 10px; background: var(--surface); box-shadow: 0 2px 8px rgb(20 30 50 / 3%); }
  .toolbar { display: flex; flex-wrap: wrap; gap: 12px; align-items: center; padding: 14px; }
  .select-field { --choice-height: 38px; --choice-bg: var(--bg); flex: 0 1 130px; min-width: 100px; }
  .device-filter { flex-basis: 140px; }
  .search-field { display: flex; align-items: center; gap: 10px; flex: 1 1 260px; min-width: 160px; max-width: 360px; height: 38px; border: 1px solid var(--line); border-radius: 6px; padding: 0 10px; background: var(--bg); color: var(--fg-dim); }
  .search-field input { width: 100%; min-width: 0; height: 100%; border: 0; outline: none; padding: 0; font: inherit; font-size: 13px; background: transparent; color: var(--fg); }
  .search-field input::placeholder { color: var(--fg-dim); opacity: .8; }
  .search-field:focus-within { outline: 2px solid var(--accent); outline-offset: 2px; }
  .rule-list { display: grid; gap: 16px; min-width: 0; }
  .rule-card { min-width: 0; padding: 18px; }
  .rule-header { display: flex; flex-wrap: wrap; gap: 14px; align-items: center; padding-bottom: 15px; border-bottom: 1px solid var(--line); }
  .source-icon { display: grid; place-items: center; flex: 0 0 48px; height: 48px; border-radius: 9px; background: var(--action-bg); color: var(--fg-muted); font-size: 24px; font-weight: 650; }
  .source-icon.codex { background: var(--dot-ring); color: var(--accent); }
  .source-icon.claude { background: color-mix(in srgb, var(--token-output) 12%, transparent); color: var(--token-output); }
  .source-icon.antigravity { background: color-mix(in srgb, #0ea5e9 12%, transparent); color: #0ea5e9; }
  .source-copy { min-width: 0; }
  h4 { margin: 0 0 4px; font-size: 17px; font-weight: 650; }
  .device { display: flex; align-items: center; gap: 6px; margin: 0; color: var(--fg-dim); font-size: 12px; }
  .device span { max-width: 230px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .account-name { margin: 4px 0 0; color: var(--fg-dim); font-size: 11px; overflow-wrap: anywhere; }
  .state-badge { display: inline-flex; align-items: center; gap: 7px; padding: 5px 10px; border-radius: 999px; background: var(--action-bg); color: var(--fg-dim); font-size: 12px; margin-left: 8px; }
  .state-badge > span { width: 8px; height: 8px; background: currentColor; border-radius: 50%; }
  .state-badge.enabled { color: var(--enabled-fg); background: var(--enabled-bg); }
  .test-rule-button { margin-left: auto; min-height: 28px; padding: 4px 10px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); color: var(--fg-muted); font: inherit; font-size: 12px; cursor: pointer; }
  .test-rule-button:hover:not(:disabled) { color: var(--fg); border-color: var(--accent); }
  .host-notice { margin: 0; padding: 9px 12px; border: 1px solid var(--line); border-radius: 8px; background: var(--bg); color: var(--fg-muted); font-size: 12px; }
  .rule-controls { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); padding-top: 15px; }
  .rule-control { min-width: 0; padding: 0 14px; }
  .rule-control:first-child { padding-left: 0; }
  .rule-control:last-child { padding-right: 0; }
  .rule-control + .rule-control { border-left: 1px solid var(--line); }
  .control-label { display: block; margin-bottom: 9px; font-size: 12px; font-weight: 550; color: var(--fg-dim); }
  .switch { display: inline-flex; align-items: center; vertical-align: middle; width: 37px; height: 22px; padding: 2px; border: 1px solid var(--rim); border-radius: 999px; background: var(--track); cursor: pointer; }
  .switch span { display: block; width: 16px; height: 16px; border-radius: 50%; background: var(--fg-muted); transition: transform 120ms ease; }
  .switch.on { background: var(--accent-button); border-color: var(--accent-button); }
  .switch.on span { transform: translateX(14px); background: var(--accent-on-button); }
  .threshold { display: flex; align-items: center; gap: 8px; color: var(--fg-dim); font-size: 12px; }
  .threshold input { width: min(100%, 98px); min-width: 0; height: 34px; padding: 0 6px 0 9px; border: 1px solid var(--line); border-radius: 6px; background: var(--bg); color: var(--fg); font: inherit; font-size: 13px; }
  .threshold span { flex: none; }
  .threshold input::-webkit-inner-spin-button { opacity: 1; cursor: pointer; }
  button:focus-visible, .threshold input:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  button:disabled, input:disabled { opacity: .45; cursor: default; }
  .empty { border: 1px solid var(--line); border-radius: 10px; margin: 0; text-align: center; color: var(--fg-dim); padding: 32px 16px; }
  .explainer { padding: 0; font-size: 12px; color: var(--fg-dim); }
  .explainer strong { color: var(--fg-muted); font-weight: 550; }
  .explainer p { margin: 6px 0 0; line-height: 1.7; }
  .notice, .error { margin: 0; font-size: 13px; }
  .notice { color: var(--accent); }
  .error { color: var(--danger); overflow-wrap: anywhere; }
  @container (max-width: 760px) {
    .rule-controls { grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 18px 0; }
    .rule-control:nth-child(odd) { border-left: 0; padding-left: 0; }
    .rule-control:last-child { grid-column: 1 / -1; }
    .search-field { max-width: none; }
  }
  @container (max-width: 400px) {
    .select-field { flex: 1; }
    .search-field { flex-basis: 100%; }
    .rule-controls { grid-template-columns: minmax(0, 1fr); gap: 14px; }
    .rule-control[class] { padding: 0; border-left: 0; }
    .rule-control + .rule-control { border-top: 1px solid var(--line); padding-top: 12px; }
    .state-badge { margin-left: 0; }
    .device span { max-width: 150px; }
  }
  @media (prefers-color-scheme: dark) { .rules-page { --enabled-fg: #76d39a; --enabled-bg: #76d39a1c; } }
  @media (prefers-reduced-motion: reduce) { .switch span { transition: none; } }
</style>
