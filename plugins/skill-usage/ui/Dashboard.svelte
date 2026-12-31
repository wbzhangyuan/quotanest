<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { createClient, type PluginContext } from "../../../packages/plugin-sdk/src";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import {
    buildCsv,
    formatDateTime,
    formatShortDate,
    statusLabels,
    type ChartMetric,
    type DetailTab,
    type RefreshResult,
    type SkillRow,
    type SummaryResponse,
    type TimeRange,
  } from "./lib/types";

  let { context, timeZone }: { context: PluginContext; timeZone: string | null } = $props();
  const client = createClient(untrack(() => context));

  let rootEl: HTMLElement | undefined;
  let showStandaloneTitle = $state(false);
  let range = $state<TimeRange>("all");
  let chartMetric = $state<ChartMetric>("sessions");
  let activeTab = $state<DetailTab>("unused");
  let selectedGroup = $state("all");
  let searchQuery = $state("");

  let summary = $state<SummaryResponse | null>(null);
  let loading = $state(true);
  let refreshing = $state(false);
  let error = $state("");
  let exportNotice = $state("");
  let requestVersion = 0;

  async function loadSummary(targetRange = range) {
    const version = ++requestVersion;
    try {
      const next = await client.command<SummaryResponse>("summary", { range: targetRange });
      if (version === requestVersion) {
        summary = next;
        error = "";
        loading = false;
      }
    } catch (cause) {
      if (version === requestVersion) {
        error = `读取 Skill 统计失败：${cause instanceof Error ? cause.message : String(cause)}`;
        loading = false;
      }
    }
  }

  async function handleRefresh() {
    if (refreshing) return;
    refreshing = true;
    error = "";
    try {
      await client.command<RefreshResult>("refresh", { force: false });
      await loadSummary(range);
    } catch (cause) {
      error = `触发刷新失败：${cause instanceof Error ? cause.message : String(cause)}`;
    } finally {
      refreshing = false;
    }
  }

  function selectRange(next: TimeRange) {
    if (range === next) return;
    range = next;
    void loadSummary(next);
  }

  function exportCsv() {
    if (!summary) return;
    const rows = activeTab === "extras" ? filteredRows : summary.rows;
    const csv = buildCsv(rows, timeZone);
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8;" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    const stamp = new Date().toISOString().slice(0, 10);
    link.href = url;
    link.download = `skill-usage-${range}-${stamp}.csv`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
    exportNotice = `已导出 ${rows.length} 条记录`;
    setTimeout(() => {
      if (exportNotice) exportNotice = "";
    }, 3000);
  }

  onMount(() => {
    showStandaloneTitle = Boolean(rootEl?.closest(".fallback"));
    let disposed = false;
    let offChanged: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await client.listen("changed", () => {
          if (!disposed) void loadSummary(range);
        });
        if (disposed) stop();
        else offChanged = stop;
      } catch {
        // 订阅失败时仍可通过手动刷新读取。
      }
      if (!disposed) await loadSummary(range);
    })();
    return () => {
      disposed = true;
      offChanged?.();
    };
  });

  const meta = $derived(summary?.meta ?? null);
  const groups = $derived(summary?.groups ?? []);
  const allRows = $derived(summary?.rows ?? []);
  const extraRows = $derived(summary?.extras ?? []);

  const unusedRows = $derived(allRows.filter(row => row.sessions === 0));
  const usedRows = $derived(allRows.filter(row => row.sessions > 0));

  const top20 = $derived.by(() => {
    const list = [...usedRows];
    list.sort((a, b) => {
      const primary = chartMetric === "sessions" ? b.sessions - a.sessions : b.calls - a.calls;
      return primary || b.calls - a.calls || a.name.localeCompare(b.name);
    });
    return list.slice(0, 20);
  });

  const topMax = $derived(
    Math.max(
      1,
      ...top20.map(row => (chartMetric === "sessions" ? row.sessions : row.calls)),
    ),
  );

  const tabBaseRows = $derived<SkillRow[]>(
    activeTab === "unused"
      ? unusedRows
      : activeTab === "used"
        ? usedRows
        : activeTab === "extras"
          ? extraRows
          : allRows,
  );

  const filteredRows = $derived.by(() => {
    const query = searchQuery.trim().toLowerCase();
    return tabBaseRows.filter(row => {
      if (activeTab !== "extras" && selectedGroup !== "all" && row.groupId !== selectedGroup) {
        return false;
      }
      if (!query) return true;
      return (
        row.name.toLowerCase().includes(query) ||
        row.group.toLowerCase().includes(query) ||
        (row.sourceDetail?.toLowerCase().includes(query) ?? false)
      );
    });
  });

  function barParts(row: SkillRow) {
    const agy = chartMetric === "sessions" ? row.agy : row.agyCalls;
    const codex = chartMetric === "sessions" ? row.codex : row.codexCalls;
    const claude = chartMetric === "sessions" ? row.claude : row.claudeCalls;
    const total = chartMetric === "sessions" ? row.sessions : row.calls;
    return { agy, codex, claude, total };
  }
</script>

<section class="skill-usage" bind:this={rootEl} aria-label="Skill 使用率" aria-busy={loading || summary?.scanning}>
  <header class="su-head">
    <div class="su-title">
      {#if showStandaloneTitle}
        <div class="su-heading-row">
          <h2>Skill 使用率</h2>
          {#if summary?.scanning}
            <span class="badge scanning" role="status">后台扫描中…</span>
          {/if}
        </div>
      {/if}
      <p class="su-subtitle">
        {#if !showStandaloneTitle && summary?.scanning}
          <span class="badge scanning inline-badge" role="status">后台扫描中…</span>
        {/if}
        {#if meta}
          已扫描 {meta.scannedSessions.toLocaleString()} 个会话（AGY {meta.agySessions} · Codex {meta.codexSessions} · Claude {meta.claudeSessions}）· 更新于 {formatDateTime(summary?.updatedAt ?? null, timeZone)}
        {:else if loading}
          正在读取本机 Skill 盘点与增量缓存…
        {:else}
          暂无扫描数据
        {/if}
      </p>
    </div>

    <div class="su-actions">
      <div class="segmented-control range-tabs" role="group" aria-label="统计时间范围">
        {#each [{ id: "all", label: "全部" }, { id: "30d", label: "近 30 天" }, { id: "7d", label: "近 7 天" }] as item}
          <button
            type="button"
            aria-pressed={range === item.id}
            onclick={() => selectRange(item.id as TimeRange)}
          >{item.label}</button>
        {/each}
      </div>
      <button
        type="button"
        class="action-btn"
        disabled={refreshing || summary?.scanning}
        aria-busy={refreshing || summary?.scanning}
        onclick={() => void handleRefresh()}
      >
        <span class:spinning={refreshing || summary?.scanning}><Icon name="refresh" size={15} /></span>
        {refreshing || summary?.scanning ? "扫描中…" : "刷新"}
      </button>
      <button
        type="button"
        class="action-btn"
        disabled={!summary || (allRows.length === 0 && extraRows.length === 0)}
        onclick={exportCsv}
      >
        <Icon name="download" size={15} />
        导出 CSV
      </button>
    </div>
  </header>

  {#if exportNotice}
    <p class="notice" role="status">{exportNotice}</p>
  {/if}
  {#if error}
    <div class="alert" role="alert">
      <span>{error}</span>
      <button type="button" onclick={() => void loadSummary(range)}>重试</button>
    </div>
  {/if}
  {#if summary?.lastError}
    <div class="alert" role="alert">
      <span>缓存落盘提醒：{summary.lastError}</span>
    </div>
  {/if}

  {#if meta}
    <section class="kpi-grid" aria-label="核心使用率指标">
      <article class="kpi-card">
        <span class="kpi-label">已启用 Skill 总数</span>
        <strong class="kpi-value">{meta.totalEnabled}</strong>
        <small class="kpi-note">覆盖本地、Gemini 插件与 Bot 目录</small>
      </article>
      <article class="kpi-card kpi-positive">
        <span class="kpi-label">有调用记录</span>
        <strong class="kpi-value">{meta.usedEnabled}<span class="kpi-pct">{meta.usedRate.toFixed(1)}%</span></strong>
        <small class="kpi-note">累计业务读取 {meta.totalCalls.toLocaleString()} 次</small>
      </article>
      <article class="kpi-card kpi-warn">
        <span class="kpi-label">零调用闲置数</span>
        <strong class="kpi-value">{meta.unusedEnabled}</strong>
        <small class="kpi-note">含仅维护改动与从未触发的 Skill</small>
      </article>
      <article class="kpi-card kpi-danger">
        <span class="kpi-label">插件冗余率</span>
        <strong class="kpi-value">{meta.pluginTotal > 0 ? `${meta.pluginRedundancyRate.toFixed(1)}%` : "—"}</strong>
        <small class="kpi-note">
          {#if meta.pluginTotal > 0}
            Gemini 插件闲置 {meta.pluginUnused} / {meta.pluginTotal}
          {:else}
            未检测到已启用的 Gemini 插件 Skill
          {/if}
        </small>
      </article>
    </section>

    <div class="mid-grid">
      <section class="panel" aria-labelledby="su-groups-heading">
        <div class="panel-head">
          <h3 id="su-groups-heading">来源分组调用率</h3>
          <span class="panel-meta">按首次命中归类去重</span>
        </div>
        {#if groups.length > 0}
          <div class="group-list">
            {#each groups as g (g.id)}
              <div class="group-row">
                <div class="group-top">
                  <span class="group-name">{g.label}</span>
                  <span class="group-nums">
                    <b>{g.used}</b> / {g.total} · {g.rate.toFixed(1)}%
                  </span>
                </div>
                <div class="progress-track" role="progressbar" aria-label={`${g.label} 调用率`} aria-valuenow={g.rate} aria-valuemin={0} aria-valuemax={100}>
                  <span class="progress-fill" style:width={`${Math.min(100, Math.max(0, g.rate))}%`}></span>
                </div>
                <div class="group-sub">
                  <span>闲置 {g.unused} 个</span>
                  <span>读取 {g.calls.toLocaleString()} 次</span>
                </div>
              </div>
            {/each}
          </div>
        {:else}
          <p class="empty-box">未检测到已启用的 Skill，可在「设置 → Skill 使用率」查看扫描目录。</p>
        {/if}
      </section>

      <section class="panel" aria-labelledby="su-top-heading">
        <div class="panel-head">
          <div>
            <h3 id="su-top-heading">Top 20 高频 Skill</h3>
          </div>
          <div class="segmented-control chart-toggle" role="group" aria-label="排行统计维度">
            <button
              type="button"
              aria-pressed={chartMetric === "sessions"}
              onclick={() => (chartMetric = "sessions")}
            >按触发会话数</button>
            <button
              type="button"
              aria-pressed={chartMetric === "calls"}
              onclick={() => (chartMetric = "calls")}
            >按总读取次数</button>
          </div>
        </div>

        <div class="legend" aria-label="引擎图例">
          <span><i class="dot agy"></i>AGY</span>
          <span><i class="dot codex"></i>Codex</span>
          <span><i class="dot claude"></i>Claude</span>
        </div>

        {#if top20.length > 0}
          <div class="bars-list">
            {#each top20 as row (row.name)}
              {@const parts = barParts(row)}
              {@const scale = Math.max(1, parts.agy + parts.codex + parts.claude)}
              {@const widthPct = (parts.total / topMax) * 100}
              <div
                class="bar-row"
                title={`${row.name}：总计 ${parts.total}（AGY ${parts.agy} / Codex ${parts.codex} / Claude ${parts.claude}）`}
              >
                <span class="bar-name" title={row.name}>{row.name}</span>
                <div class="bar-track">
                  <div class="bar-stack" style:width={`${Math.max(2, widthPct)}%`}>
                    {#if parts.agy > 0}
                      <span class="seg agy" style:width={`${(parts.agy / scale) * 100}%`}></span>
                    {/if}
                    {#if parts.codex > 0}
                      <span class="seg codex" style:width={`${(parts.codex / scale) * 100}%`}></span>
                    {/if}
                    {#if parts.claude > 0}
                      <span class="seg claude" style:width={`${(parts.claude / scale) * 100}%`}></span>
                    {/if}
                  </div>
                </div>
                <span class="bar-val">{parts.total}</span>
              </div>
            {/each}
          </div>
        {:else}
          <p class="empty-box">当前时间范围内暂无 Skill 业务调用记录。</p>
        {/if}
      </section>
    </div>

    <section class="panel details-panel" aria-labelledby="su-details-heading">
      <div class="details-head">
        <div>
          <h3 id="su-details-heading">全量明细与零调用排查</h3>
        </div>
        <div class="details-controls">
          <div class="segmented-control detail-tabs" role="tablist" aria-label="明细分类">
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "unused"}
              onclick={() => (activeTab = "unused")}
            >零调用闲置 ({unusedRows.length})</button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "used"}
              onclick={() => (activeTab = "used")}
            >已调用 ({usedRows.length})</button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "all"}
              onclick={() => (activeTab = "all")}
            >全部已启用 ({allRows.length})</button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === "extras"}
              onclick={() => (activeTab = "extras")}
            >内置/历史 ({extraRows.length})</button>
          </div>

          <div class="filter-inputs">
            {#if activeTab !== "extras"}
              <select
                class="group-select"
                aria-label="按来源分组筛选"
                bind:value={selectedGroup}
              >
                <option value="all">全部分组</option>
                {#each groups as g (g.id)}
                  <option value={g.id}>{g.label}</option>
                {/each}
              </select>
            {/if}
            <label class="search-box">
              <Icon name="search" size={14} />
              <input
                type="search"
                placeholder="搜索 Skill 名称…"
                aria-label="搜索 Skill 名称"
                bind:value={searchQuery}
              />
            </label>
          </div>
        </div>
      </div>

      {#if (summary?.truncatedExtrasCount ?? 0) > 0 && activeTab === "extras"}
        <p class="truncate-note" role="status">
          内置/历史记录过多，为保证响应速度与消息大小安全，已按调用频次优先保留前 {extraRows.length.toLocaleString()} 项，省略其余 {(summary?.truncatedExtrasCount ?? 0).toLocaleString()} 项低频记录。
        </p>
      {/if}

      <div class="table-wrap">
        <table aria-label="Skill 使用率明细表">
          <thead>
            <tr>
              <th scope="col">Skill 名称</th>
              <th scope="col">来源分组</th>
              <th scope="col" class="num">触发会话</th>
              <th scope="col" class="num">读取次数</th>
              <th scope="col" class="num">AGY</th>
              <th scope="col" class="num">Codex</th>
              <th scope="col" class="num">Claude</th>
              <th scope="col" class="num">维护改动</th>
              <th scope="col">最近调用</th>
              <th scope="col">状态</th>
            </tr>
          </thead>
          <tbody>
            {#each filteredRows as row (`${row.groupId}:${row.name}`)}
              <tr>
                <td class="name-cell">
                  <span class="skill-name" title={row.name}>{row.name}</span>
                  {#if row.sourceDetail}
                    <span class="sub-tag">{row.sourceDetail}</span>
                  {/if}
                </td>
                <td class="muted-cell">{row.group}</td>
                <td class="num">{row.sessions}</td>
                <td class="num">{row.calls}</td>
                <td class="num muted-cell">{row.agy}</td>
                <td class="num muted-cell">{row.codex}</td>
                <td class="num muted-cell">{row.claude}</td>
                <td class="num muted-cell">{row.maint}</td>
                <td class="muted-cell" title={row.lastUsedAt ?? undefined}>{formatShortDate(row.lastUsedAt, timeZone)}</td>
                <td>
                  <span class={`status-pill status-${row.status}`}>{statusLabels[row.status] ?? row.status}</span>
                </td>
              </tr>
            {:else}
              <tr>
                <td colspan="10" class="empty-cell">当前筛选条件下暂无 Skill 记录</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>
  {:else if loading}
    <div class="panel empty-box">正在初始化 Skill 使用率统计…</div>
  {/if}
</section>

<style>
  .skill-usage {
    color: var(--fg);
    display: flex;
    flex-direction: column;
    gap: 14px;
    min-width: 0;
  }
  .su-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 12px;
    flex-wrap: wrap;
  }
  .su-heading-row {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  h2 {
    margin: 0;
    font-size: 17px;
    font-weight: 700;
  }
  h3 {
    margin: 0;
    font-size: 14px;
    font-weight: 700;
  }
  .su-subtitle {
    margin: 4px 0 0;
    font-size: 12px;
    color: var(--fg-muted);
  }
  .su-actions {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .range-tabs button,
  .chart-toggle button,
  .detail-tabs button {
    padding: 6px 11px;
    font-size: 12px;
  }
  .detail-tabs > button[role="tab"] {
    border: 0;
    border-radius: 4px;
    background: transparent;
    color: var(--segment-muted);
    font-weight: 400;
    white-space: nowrap;
  }
  .detail-tabs > button[role="tab"][aria-selected="false"]:hover:not(:disabled) {
    background: var(--hover);
  }
  .detail-tabs > button[role="tab"][aria-selected="true"] {
    background: var(--segment-selected);
    color: var(--segment-fg);
    box-shadow: 0 1px 3px #1522410a;
  }
  .action-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 6px 11px;
    background: var(--dash-panel, var(--surface));
    color: var(--fg);
    font-size: 12px;
    cursor: pointer;
  }
  .action-btn:hover:not(:disabled) {
    background: var(--hover);
  }
  .action-btn:focus-visible,
  select:focus-visible,
  input:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .action-btn:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .badge.scanning {
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
    font-weight: 600;
  }
  .inline-badge {
    margin-right: 6px;
  }
  .truncate-note {
    margin: 0 0 10px;
    padding: 8px 10px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--warn) 14%, transparent);
    color: var(--fg);
    font-size: 12px;
  }
  .notice {
    margin: 0;
    padding: 8px 12px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--token-cache-read, #16836b) 12%, transparent);
    color: var(--token-cache-read, #16836b);
    font-size: 12px;
  }
  .alert {
    padding: 9px 12px;
    border-radius: 6px;
    background: var(--action-bg);
    color: var(--danger);
    font-size: 12px;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
  }
  .alert button {
    border: 1px solid var(--line);
    border-radius: 5px;
    padding: 4px 10px;
    background: var(--surface);
    color: var(--fg);
    font-size: 12px;
  }
  .kpi-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 12px;
  }
  .kpi-card {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 15px 14px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--bg);
    min-width: 0;
  }
  .kpi-label {
    font-size: 12px;
    color: var(--fg-muted);
    font-weight: 550;
  }
  .kpi-value {
    font-size: 24px;
    font-weight: 750;
    line-height: 1.2;
    font-variant-numeric: tabular-nums;
    display: flex;
    align-items: baseline;
    gap: 8px;
  }
  .kpi-pct {
    font-size: 13px;
    font-weight: 600;
    color: var(--token-cache-read, #16836b);
  }
  .kpi-warn .kpi-value {
    color: var(--warn);
  }
  .kpi-danger .kpi-value {
    color: var(--danger);
  }
  .kpi-note {
    font-size: 11px;
    color: var(--fg-dim);
  }
  .mid-grid {
    display: grid;
    grid-template-columns: minmax(260px, 1fr) minmax(0, 1.65fr);
    gap: 12px;
  }
  .panel {
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--dash-panel, var(--surface));
    padding: 14px 16px;
    min-width: 0;
  }
  .panel-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .panel-meta {
    font-size: 11px;
    color: var(--fg-dim);
  }
  .group-list {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  .group-row {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }
  .group-top,
  .group-sub {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
    font-size: 12px;
  }
  .group-name {
    font-weight: 600;
  }
  .group-nums {
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .group-nums b {
    color: var(--fg);
  }
  .group-sub {
    font-size: 11px;
    color: var(--fg-dim);
  }
  .progress-track {
    height: 7px;
    border-radius: 999px;
    background: var(--track);
    overflow: hidden;
  }
  .progress-fill {
    display: block;
    height: 100%;
    border-radius: inherit;
    background: var(--accent);
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 14px;
    margin-bottom: 10px;
    font-size: 11px;
    color: var(--fg-muted);
  }
  .legend span {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .dot {
    display: inline-block;
    width: 9px;
    height: 9px;
    border-radius: 3px;
  }
  .dot.agy,
  .seg.agy {
    background: var(--dash-blue, #438cff);
  }
  .dot.codex,
  .seg.codex {
    background: var(--token-cache-read, #16836b);
  }
  .dot.claude,
  .seg.claude {
    background: var(--dash-claude, #fb8b2d);
  }
  .bars-list {
    display: flex;
    flex-direction: column;
    gap: 7px;
    max-height: 360px;
    overflow-y: auto;
    padding-right: 4px;
  }
  .bar-row {
    display: grid;
    grid-template-columns: minmax(110px, 180px) minmax(0, 1fr) 44px;
    align-items: center;
    gap: 10px;
    font-size: 12px;
  }
  .bar-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 11px;
  }
  .bar-track {
    height: 12px;
    border-radius: 4px;
    background: var(--track);
    overflow: hidden;
  }
  .bar-stack {
    display: flex;
    height: 100%;
    border-radius: 4px;
    overflow: hidden;
  }
  .seg {
    display: block;
    height: 100%;
  }
  .bar-val {
    text-align: right;
    font-variant-numeric: tabular-nums;
    font-weight: 600;
    color: var(--fg-muted);
  }
  .details-head {
    display: flex;
    flex-direction: column;
    gap: 10px;
    margin-bottom: 12px;
  }
  .details-controls {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .filter-inputs {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .group-select {
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 5px 8px;
    background: var(--bg);
    color: var(--fg);
    font-size: 12px;
  }
  .search-box {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 8px;
    background: var(--bg);
    color: var(--fg-muted);
  }
  .search-box input {
    border: 0;
    background: transparent;
    color: var(--fg);
    font-size: 12px;
    width: 170px;
    outline: none;
  }
  .table-wrap {
    overflow-x: auto;
    max-height: 440px;
    overflow-y: auto;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 12px;
    white-space: nowrap;
  }
  th,
  td {
    padding: 8px 10px;
    border-bottom: 1px solid var(--line);
    text-align: left;
  }
  th {
    position: sticky;
    top: 0;
    background: var(--bg);
    color: var(--fg-muted);
    font-weight: 600;
    font-size: 11px;
    z-index: 1;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .name-cell {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 280px;
  }
  .skill-name {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .sub-tag {
    font-size: 10px;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--action-bg);
    color: var(--fg-dim);
    flex: none;
  }
  .muted-cell {
    color: var(--fg-muted);
  }
  .status-pill {
    display: inline-block;
    font-size: 11px;
    font-weight: 600;
    padding: 2px 7px;
    border-radius: 999px;
  }
  .status-high {
    background: color-mix(in srgb, var(--token-cache-read, #16836b) 16%, transparent);
    color: var(--token-cache-read, #16836b);
  }
  .status-normal {
    background: color-mix(in srgb, var(--accent) 14%, transparent);
    color: var(--accent);
  }
  .status-low {
    background: var(--action-bg);
    color: var(--fg-muted);
  }
  .status-maint-only {
    background: color-mix(in srgb, var(--warn) 18%, transparent);
    color: var(--warn);
  }
  .status-unused {
    background: color-mix(in srgb, var(--danger) 14%, transparent);
    color: var(--danger);
  }
  .empty-box,
  .empty-cell {
    padding: 24px 12px;
    text-align: center;
    color: var(--fg-muted);
    font-size: 12px;
  }
  .spinning {
    display: inline-flex;
    animation: su-spin 1s linear infinite;
  }
  @keyframes su-spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .spinning {
      animation: none;
    }
  }
  @media (max-width: 1024px) {
    .kpi-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .mid-grid {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  @media (max-width: 640px) {
    .kpi-grid {
      grid-template-columns: minmax(0, 1fr);
    }
    .bar-row {
      grid-template-columns: minmax(80px, 120px) minmax(0, 1fr) 36px;
    }
    .search-box input {
      width: 130px;
    }
  }
</style>
