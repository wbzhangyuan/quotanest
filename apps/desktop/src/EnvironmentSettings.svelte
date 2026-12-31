<script lang="ts">
  import { onMount } from "svelte";
  import type { Check } from "$protocol/Check";
  import type { CheckState } from "$protocol/CheckState";
  import { environmentCheck } from "./ipc";
  import Icon from "./Icon.svelte";

  const labels: Record<CheckState, string> = {
    ready: "正常", attention: "需检查", blocked: "无法启动",
    optional: "未检测到", pending: "待确认", disabled: "已关闭",
  };
  let { onopen, usagePage }: { onopen: (page: string) => void; usagePage?: string } = $props();
  let rows = $state<Check[]>([]);
  let busy = $state(false);
  let failed = $state(false);
  let checked = $state("");
  const optional = $derived(rows.filter(row => row.state === "optional"));
  const groups = $derived.by(() => {
    const priority = (group: string) => issues.some(item => item.group === group) ? 0
      : group === "应用运行" ? 1 : rows.some(row => row.group === group && row.state === "disabled") ? 3 : 2;
    return [...new Set(rows.filter(row => row.state !== "optional").map(row => row.group))]
      .sort((a, b) => priority(a) - priority(b));
  });
  const issues = $derived(rows.filter(item => item.state === "attention" || item.state === "blocked"));
  const pending = $derived(rows.filter(item => item.state === "pending").length);
  const affected = $derived([...new Set(issues.map(item => item.group))].join("、"));
  const summary = $derived(issues.length ? `${affected} 共 ${issues.length} 项需处理`
    : rows.some(row => row.label === "用量插件" && row.state === "disabled") ? "用量插件未启用"
    : "未发现阻断问题");
  const noSource = $derived(rows.some(row => row.state === "optional") &&
    rows.every(row => row.group === "应用运行" || row.state === "optional"));

  async function run() {
    if (busy) return;
    busy = true;
    failed = false;
    try {
      const result = await environmentCheck();
      if (!result.length) throw new Error();
      rows = result;
      checked = new Date().toLocaleTimeString("zh-CN", { hour12: false });
    } catch {
      failed = true;
    } finally {
      busy = false;
    }
  }
  onMount(() => { void run(); });
</script>

<header class="settings-page-heading">
  <div><h1>环境检测</h1><p>仅检查本机状态和最近的采集结果，不会发起额度请求或修改设置。</p></div>
  <button type="button" class="settings-button primary" disabled={busy} onclick={run} data-setting="diagnose">
    <Icon name="refresh" size={14} />{busy ? "检测中…" : failed ? "重试" : "重新检测"}
  </button>
</header>
{#if failed}
  <p role="alert">检测未完成，请重试。{checked ? "下方保留上次结果。" : ""}</p>
{/if}
<div class="summary" class:attention={issues.length > 0} role="status">
  {#if busy}正在检查本机环境…
  {:else if checked}
    <strong>{noSource && !issues.length ? "未发现可采集的客户端" : summary}{pending ? `，${pending} 项待确认` : ""}</strong>
    <span>上次检测 {checked}</span>
  {/if}
</div>
<div aria-busy={busy}>
  {#each groups as group (group)}
    <section class="settings-section" aria-label={group}>
      <div class="settings-meta"><h2>{group}</h2>
        {#if group === "应用运行"}<p>优先检查采集服务与用量插件。</p>
          <button class="settings-button" onclick={() => onopen("plugins")}>插件管理</button>
          {#if usagePage}
            <button class="settings-button" onclick={() => onopen(usagePage!)}>AI 来源</button>
          {/if}
        {:else if group === "Codex"}<p>支持 ChatGPT 和 Codex 桌面版。</p>
        {:else}<p>仅在使用此来源时需要。</p>{/if}
      </div>
      <div class="settings-controls settings-table">
        {#each rows.filter(item => item.group === group) as item (item.label)}
          <div class="settings-row">
            <div><strong>{item.label}</strong><p>{item.detail}</p>
              {#if usagePage && item.label === "主界面显示" && item.state === "disabled"}
                <button class="settings-button" onclick={() => onopen("dashboard")}>主界面设置</button>
              {/if}
            </div>
            <span class="settings-badge" class:normal={item.state === "ready"}
              class:issue={item.state === "attention" || item.state === "blocked"}>{labels[item.state]}</span>
          </div>
        {/each}
      </div>
    </section>
  {/each}
  {#if optional.length}
    <details>
      <summary>其他来源 · 未检测到 {optional.length} 项</summary>
      <p class="settings-note">仅在使用这些客户端时需要安装。</p>
      {#each optional as item}
        <div class="settings-row"><strong>{item.group}</strong><p>{item.detail}</p></div>
      {/each}
    </details>
  {/if}
</div>

<style>
  button { display: inline-flex; align-items: center; gap: 6px; }
  details { padding: 14px 0; color: var(--fg-muted); }
  summary { cursor: pointer; }
  .settings-meta button { margin-top: 10px; }
  .summary.attention { background: color-mix(in srgb, #ec9b28 10%, var(--surface)); border-color: #ec9b2855; }
  .summary { padding: 16px; margin: 4px 0 12px; border: 1px solid var(--line); border-radius: 10px; background: var(--bg); display: flex; align-items: center; justify-content: space-between; gap: 6px; flex-wrap: wrap; }
  .summary span { font-size: 12px; color: var(--fg-muted); }
  strong { font-weight: 600; }
  .settings-row p { overflow-wrap: anywhere; margin-top: 2px; }
  .issue, [role="alert"] { color: var(--danger); }
  .issue { background: color-mix(in srgb, var(--danger) 9%, var(--surface)); }
</style>
