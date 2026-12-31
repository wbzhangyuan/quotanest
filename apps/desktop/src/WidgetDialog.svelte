<script lang="ts">
  import { onMount } from "svelte";
  import ChoicePicker from "./ChoicePicker.svelte";
  import Icon from "./Icon.svelte";
  import { desktopSettings, reportSnapshot, setWidgetPreferences, onReport } from "./ipc";
  import type { WidgetPreferences } from "$protocol/WidgetPreferences";
  import type { UsageReport } from "$protocol/UsageReport";
  let { kind, onclose }: { kind: string; onclose: () => void } = $props();
  let dialog: HTMLDialogElement;
  let selection = $state<WidgetPreferences>({ vendor: "codex", accountKey: null, quotaModel: null, tokenModel: null });
  let report = $state<UsageReport | null>(null);
  let busy = $state(true);
  let error = $state("");
  let loaded = $state(false);
  const names: Record<string, string> = { quota: "剩余额度 · 小号", tokens: "今日 Token · 小号", overview: "额度与用量 · 中号", details: "今日用量明细 · 大号" };
  let hasQuota = $derived(kind === "quota" || kind === "overview");
  let hasTokens = $derived(kind !== "quota");
  let accounts = $derived(report?.accounts.filter(a => a.vendor === selection.vendor) ?? []);
  let quotaModels = $derived([...new Set(report?.quotas.filter(q => q.vendor === selection.vendor).flatMap(q => q.modelFamily && !q.modelFamily.startsWith("usage-share:") ? [q.modelFamily] : []) ?? [])].sort());
  let tokenModels = $derived([...new Set(report?.usage.filter(b => b.vendor === selection.vendor).map(b => b.model) ?? [])].sort());
  onMount(() => {
    dialog.showModal();
    let mounted = true;
    let unlisten: (() => void) | undefined;
    desktopSettings().then(settings => {
      if (!mounted) return;
      selection = settings.preferences.widgets[kind] ?? selection;
      loaded = true;
    }).catch(e => { if (mounted) error = String(e); }).finally(() => { if (mounted) busy = false; });
    // 先订阅再取快照；冷启动采集尚未就绪时等待首份报告，不覆盖已保存偏好。
    onReport(snapshot => { if (mounted) report = snapshot.report; }).then(off => {
      if (!mounted) { off(); return; }
      unlisten = off;
      void reportSnapshot().then(snapshot => { if (mounted && !report) report = snapshot?.report ?? null; }).catch(() => {});
    }).catch(e => { if (mounted) error = String(e); });
    return () => { mounted = false; unlisten?.(); };
  });
  async function save(event: SubmitEvent) {
    event.preventDefault();
    if (!loaded || busy) return;
    busy = true; error = "";
    try { await setWidgetPreferences(kind, selection); dialog.close(); }
    catch (e) { error = String(e); }
    finally { busy = false; }
  }
</script>

<dialog bind:this={dialog} aria-labelledby="widget-title" onclose={onclose}>
  <button class="close" type="button" aria-label="关闭小组件设置" onclick={() => dialog.close()}><Icon name="close" size={18} /></button>
  <h2 id="widget-title">小组件设置</h2>
  <p class="subtitle">{names[kind] ?? "桌面小组件"}</p>
  <form onsubmit={save}>
    <fieldset disabled={busy || !loaded}>
      <ChoicePicker id="widget-agent" label="AI Agent" value={selection.vendor} disabled={busy || !loaded}
        options={[{ value: "codex", label: "Codex" }, { value: "claude", label: "Claude Code" }]}
        onchange={value => { if (value !== selection.vendor && value) selection = { vendor: value, accountKey: null, quotaModel: null, tokenModel: null }; }} />
      {#if hasQuota}
        <ChoicePicker id="widget-account" label="额度账号" value={selection.accountKey} disabled={busy || !loaded}
          options={[
            { value: null, label: "跟随当前账号" },
            ...accounts.map((account, i) => ({ value: account.key, label: `${account.email ?? `账号 ${i + 1}`}${account.plan ? ` · ${account.plan}` : ""}${account.isCurrent ? "（当前）" : ""}` })),
            ...(selection.accountKey && !accounts.some(a => a.key === selection.accountKey) ? [{ value: selection.accountKey, label: "已保存的账号（暂未采集到）" }] : []),
          ]} onchange={value => selection.accountKey = value} />
        <ChoicePicker id="widget-quota-model" label="额度范围" value={selection.quotaModel} disabled={busy || !loaded}
          options={[
            { value: null, label: "账号通用额度" }, ...quotaModels.map(model => ({ value: model, label: model })),
            ...(selection.quotaModel && !quotaModels.includes(selection.quotaModel) ? [{ value: selection.quotaModel, label: `${selection.quotaModel}（暂未采集到）` }] : []),
          ]} onchange={value => selection.quotaModel = value} />
      {/if}
      {#if hasTokens}
        <ChoicePicker id="widget-token-model" label="Token 模型" value={selection.tokenModel} disabled={busy || !loaded}
          options={[
            { value: null, label: "全部模型" }, ...tokenModels.map(model => ({ value: model, label: model })),
            ...(selection.tokenModel && !tokenModels.includes(selection.tokenModel) ? [{ value: selection.tokenModel, label: `${selection.tokenModel}（暂无今日用量）` }] : []),
          ]} onchange={value => selection.tokenModel = value} />
        <p class="note">今日 Token 按应用时区统计，包含该 Agent 的全部账号。现有用量记录无法按账号拆分。</p>
      {/if}
    </fieldset>
    <p class="note">此设置应用于桌面上所有同类小组件。保存后会请求系统刷新。</p>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions"><button type="button" onclick={() => dialog.close()}>取消</button><button class="primary" disabled={busy || !loaded} type="submit">{busy ? "请稍候…" : "保存设置"}</button></div>
  </form>
</dialog>

<style>
  dialog { box-sizing: border-box; width: calc(100% - 32px); max-width: 440px; max-height: calc(100% - 32px); margin: auto; padding: 28px; border: 1px solid var(--rim); border-radius: 16px; background: var(--bg); color: var(--fg); box-shadow: 0 12px 40px rgb(0 0 0 / 20%); overflow-y: auto; }
  dialog::backdrop { background: rgb(0 0 0 / 32%); }
  h2 { margin: 0; font-size: 21px; }
  .subtitle { margin: 8px 0 22px; color: var(--fg-dim); }
  .close { position: absolute; top: 12px; right: 12px; display: grid; place-items: center; width: 32px; height: 32px; padding: 0; border: 1px solid var(--rim); border-radius: 50%; background: transparent; color: var(--fg-dim); }
  .close:hover { background: var(--hover); box-shadow: 0 2px 6px var(--line); color: var(--fg); }
  .close:active { background: var(--active); }
  .close:focus-visible { outline: none; box-shadow: 0 0 0 3px var(--rim); }
  fieldset { border: 0; padding: 0; margin: 0; display: grid; gap: 16px; min-width: 0; }
  .note { margin: 14px 0 0; color: var(--fg-dim); font-size: 12px; line-height: 1.6; }
  .actions { display: flex; justify-content: flex-end; gap: 10px; margin-top: 24px; }
  .actions button { height: 40px; padding: 0 18px; border: 1px solid var(--line); border-radius: 8px; background: var(--action-bg); color: var(--fg); font: inherit; }
  .actions .primary { background: var(--accent-button); color: var(--accent-on-button); border-color: transparent; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .error { color: var(--danger); font-size: 12px; }
</style>
