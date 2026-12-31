<script lang="ts">
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { untrack } from "svelte";
  import type { TokenBucket } from "$protocol/TokenBucket";
  import type { UsageSpeedBucket } from "$protocol/UsageSpeedBucket";
  import { costLabel, costDescription, speedLabel, speedNote } from "../../../packages/plugin-ui/src/lib/usage-metrics";
  import { detailRows, sourceName, usageCsv, type DetailGroup } from "../../../packages/plugin-ui/src/lib/dashboard";
  import { sumTokens, tokenFields, tokenLabels } from "../../../packages/plugin-ui/src/lib/tokens";
  import { formatThousands } from "../../../packages/plugin-ui/src/lib/view";

  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import SourceLogo from "../../../packages/plugin-ui/src/SourceLogo.svelte";
  import ChoicePicker from "../../../packages/plugin-ui/src/ChoicePicker.svelte";
  let { context, buckets, speeds = [], speedError = "", device, period, ready, unavailable = "", group = $bindable<DetailGroup>("model"), scopeKey, exportPeriod }: { context: PluginContext; buckets: TokenBucket[]; speeds?: UsageSpeedBucket[]; speedError?: string; device: string; period: string; ready: boolean; unavailable?: string; group?: DetailGroup; scopeKey: string; exportPeriod: string } = $props();
  const { exportUsageCsv } = createHostClient(untrack(() => context));
  let search = $state("");
  let nonzero = $state(false);
  let order = $state("descending");
  let visible = $state<string[]>([...tokenFields]);
  let selected = $state<string[]>([]);
  let exporting = $state(false);
  let message = $state("");
  let failed = $state(false);
  let filterDialog: HTMLDialogElement;
  let columnsDialog: HTMLDialogElement;
  const allRows = $derived(detailRows(buckets, group, device, speeds));
  const rows = $derived(allRows.filter(row => (!nonzero || row.total > 0) && `${sourceName(row.vendor)} ${row.model} ${row.device}`.toLowerCase().includes(search.trim().toLowerCase())).sort((a, b) => order === "ascending" ? a.total - b.total : b.total - a.total));
  const totals = $derived(sumTokens(rows));
  const selectedRows = $derived(rows.filter(row => selected.includes(row.id)));
  const fields = $derived(tokenFields.filter(field => visible.includes(field)));
  $effect(() => { scopeKey; group; search; nonzero; selected = []; message = ""; });
  $effect(() => { const ids = rows.map(row => row.id); selected = untrack(() => selected.filter(id => ids.includes(id))); });
  async function exportRows() {
    if (exporting || !ready || unavailable || !rows.length) return;
    exporting = true; message = ""; failed = false;
    try { message = `已导出至 ${await exportUsageCsv(usageCsv(selectedRows.length ? selectedRows : rows, exportPeriod))}`; }
    catch (error) { failed = true; message = `导出失败：${String(error)}`; }
    finally { exporting = false; }
  }
</script>
<section class="details panel" aria-labelledby="details-heading">
  <div class="toolbar">
    <div class="title-tabs"><h2 id="details-heading">详细用量明细</h2><div class="tabs segmented-control" role="group" aria-label="明细分组">
      {#each [{id:"device",name:"按设备"}, {id:"model",name:"按模型"}] as item}
        <button class:active={group === item.id} aria-pressed={group === item.id} onclick={() => group = item.id as DetailGroup}>{item.name}</button>
      {/each}
    </div></div>
    <div class="actions"><label class="search"><Icon name="search" size={15}/><input aria-label="搜索用量明细" placeholder="搜索设备 / 模型…" bind:value={search} /></label>
      <button class:applied={nonzero || order !== "descending"} onclick={() => filterDialog.showModal()}><Icon name="filter" size={15}/>筛选</button>
      <button disabled={exporting || !ready || !!unavailable || !rows.length} onclick={() => void exportRows()}><Icon name="download" size={15}/>{exporting ? "导出中…" : selectedRows.length ? `导出 (${selectedRows.length})` : "导出"}</button>
      <button class="icon" aria-label="设置明细列" onclick={() => columnsDialog.showModal()}><Icon name="settings" size={15}/></button>
    </div>
  </div>
  {#if message}<p class:failed role={failed ? "alert" : "status"} class="message">{message}</p>{/if}
  <div class="table-scroll"><table><thead><tr>
    <th class="select"><input type="checkbox" aria-label="选择全部明细" checked={rows.length > 0 && selectedRows.length === rows.length} onchange={event => selected = event.currentTarget.checked ? rows.map(row => row.id) : []} disabled={!ready}/></th>
    <th>模型</th><th>设备</th><th class="numeric"><button class="sort" onclick={() => order = order === "descending" ? "ascending" : "descending"}>{period === "今天" ? "今日" : "区间"} Token <span aria-label={order === "descending" ? "降序" : "升序"}>{order === "descending" ? "↓" : "↑"}</span></button></th>
    {#each fields as field}<th class="numeric">{tokenLabels[tokenFields.indexOf(field)]}</th>{/each}<th class="numeric">占比</th><th class="numeric" title="美元估算成本">成本</th><th class="numeric" title={speedError || speedNote}>速度</th>
  </tr></thead><tbody>
    {#if ready && !unavailable}
      {#each rows as row (row.id)}
        <tr class:chosen={selected.includes(row.id)}><td class="select"><input type="checkbox" aria-label={`选择 ${sourceName(row.vendor)} ${row.model} 明细`} checked={selected.includes(row.id)} onchange={event => selected = event.currentTarget.checked ? [...selected, row.id] : selected.filter(id => id !== row.id)}/></td>
          <td><span class="model"><SourceLogo vendor={row.vendor}/><span title={row.model}>{group === "model" ? row.model : sourceName(row.vendor)}</span></span></td>
          <td>{row.device}</td><td class="numeric total">{formatThousands(row.total)}</td>
          {#each fields as field}<td class="numeric">{formatThousands(row[field])}</td>{/each}<td class="numeric">{totals.total ? (row.total / totals.total * 100).toFixed(1) : "0.0"}%</td>
          <td class="numeric" title={costDescription(row)}>{costLabel(row)}</td><td class="numeric" title={speedError || `${speedNote}；${row.speedSamples} 个有效样本`}>{speedLabel(row.tokensPerSecond)}</td></tr>
      {:else}<tr><td class="empty" colspan={7 + fields.length}>{search || nonzero ? "没有符合筛选条件的用量记录" : "该时间范围暂无已入账用量"}</td></tr>{/each}
    {:else}<tr><td class="empty" colspan={7 + fields.length}>{unavailable || "正在读取历史用量…"}</td></tr>{/if}
  </tbody></table></div>
  <div class="footnote"><span>{rows.length} 条汇总记录{selectedRows.length ? ` · 已选 ${selectedRows.length} 条` : ""} · {period}</span><span>本机已入账数据 · 成本为 USD 估算 · ≈ 表示会话估算速度</span></div>
</section>
<dialog bind:this={filterDialog} aria-labelledby="filter-title"><form method="dialog"><div class="dialog-head"><h2 id="filter-title">筛选用量明细</h2><button aria-label="关闭筛选"><Icon name="close" size={18}/></button></div><label class="option"><input type="checkbox" bind:checked={nonzero}/>只显示 Token 大于 0 的记录</label><div class="option"><span>排序</span><div class="sort-picker"><ChoicePicker compact id="usage-sort" label="排序" value={order} options={[{ value: "descending", label: "Token 从高到低" }, { value: "ascending", label: "Token 从低到高" }]} onchange={value => { if (value) order = value; }}/></div></div><div class="dialog-actions"><button type="button" onclick={() => { nonzero = false; order = "descending"; search = ""; }}>重置</button><button class="primary">完成</button></div></form></dialog>
<dialog bind:this={columnsDialog} aria-labelledby="columns-title"><form method="dialog"><div class="dialog-head"><h2 id="columns-title">设置明细列</h2><button aria-label="关闭列设置"><Icon name="close" size={18}/></button></div>{#each tokenFields as field, index}<label class="option"><input type="checkbox" value={field} bind:group={visible}/>{tokenLabels[index]}</label>{/each}<div class="dialog-actions"><button class="primary">完成</button></div></form></dialog>

<style>
  .sort-picker { min-width: 190px; }
  .panel { border: 1px solid var(--line); border-radius: 7px; background: var(--dash-panel); min-width: 0; margin-top: 12px; overflow: hidden; }
  h2 { font-size: 15px; margin: 0; white-space: nowrap; }
  button { font: inherit; font-size: 11px; color: inherit; border: 1px solid var(--line); border-radius: 5px; padding: 6px 9px; background: var(--dash-panel); display: inline-flex; align-items: center; justify-content: center; gap: 6px; cursor: pointer; }
  button:hover { background: var(--hover); } button:disabled { opacity: .45; cursor: default; } button:focus-visible, input:focus-visible { outline: 2px solid var(--dash-primary); outline-offset: 2px; }
  .toolbar, .title-tabs, .actions { display: flex; align-items: center; gap: 9px; } .toolbar { padding: 0 12px; min-height: 44px; justify-content: space-between; flex-wrap: wrap; } .title-tabs { gap: 22px; }
  .tabs { align-self: center; } .tabs button { padding: 4px 10px; }
  .search { display: flex; align-items: center; gap: 6px; border: 1px solid var(--line); border-radius: 5px; background: var(--dash-bg); padding: 6px 8px; color: var(--fg-muted); } .search input { border: 0; background: transparent; color: var(--fg); font: inherit; font-size: 10px; width: 165px; min-width: 0; }
  .applied { color: var(--dash-primary); } .icon { padding: 6px; }
  .table-scroll { overflow: auto; } table { border-collapse: collapse; width: 100%; font-size: 11px; white-space: nowrap; } th,td { border-top: 1px solid var(--line); padding: 5px 12px; text-align: left; } th { font-size: 10px; background: var(--dash-bg); color: var(--fg-muted); font-weight: 550; } th+th, td+td { border-left: 1px solid var(--line); } .numeric { text-align: right; font-variant-numeric: tabular-nums; } .total { font-weight: 650; } .sort { padding: 0; border: 0; background: transparent; font-size: 10px; }
  .select { width: 17px; padding: 5px 0 5px 12px; border-right: 0; } .select+th, .select+td { border-left: 0; padding-left: 6px; } input[type="checkbox"] { width: 12px; height: 12px; margin: 0; accent-color: var(--dash-primary); vertical-align: middle; }
  .model { display: flex; align-items: center; gap: 7px; } .model>span:last-child { max-width: 165px; text-overflow: ellipsis; overflow: hidden; }
  tbody tr:hover, .chosen { background: var(--hover); } .empty { padding: 28px; text-align: center; color: var(--fg-muted); }
  .footnote { border-top: 1px solid var(--line); display: flex; justify-content: space-between; gap: 10px; flex-wrap: wrap; color: var(--fg-muted); font-size: 10px; padding: 8px 12px; } .message { padding: 6px 12px; font-size: 12px; overflow-wrap: anywhere; color: var(--dash-primary); } .failed { color: var(--danger); }
  dialog { padding: 22px; background: var(--dash-panel); color: var(--fg); border: 1px solid var(--line); border-radius: 12px; min-width: 320px; max-width: min(580px, 90vw); box-shadow: 0 24px 80px #0003; } dialog::backdrop { background: #101a3f55; } .dialog-head { display: flex; align-items: center; justify-content: space-between; gap: 24px; margin-bottom: 20px; } .dialog-head button { border: 0; padding: 3px; } .option { display: flex; align-items: center; gap: 12px; margin: 18px 0; } .dialog-actions { display: flex; justify-content: flex-end; gap: 12px; margin-top: 24px; } .primary { background: var(--dash-primary); color: white; }
  @media (max-width: 1200px) { .toolbar { padding-block: 4px; } .actions { margin: 3px 0; } .search input { width: 120px; } }
</style>
