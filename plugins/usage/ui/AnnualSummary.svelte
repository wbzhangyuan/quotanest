<script lang="ts">
  import { onMount, untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import {
    createHostClient,
    type AnnualUsageSummary,
    type LanPeerInfo,
    type LanPeerProbeResult,
  } from "../../../packages/plugin-sdk/src/host";
  import Icon from "../../../packages/plugin-ui/src/Icon.svelte";
  import { clockLabel } from "../../../packages/plugin-ui/src/lib/view";
  import { buildAnnualCardModel, formatZhPart, type AnnualHeatmapCell } from "./annual-summary";
  import { renderAnnualCardToPngBase64 } from "./annual-card-canvas";

  let {
    context,
    timeZone = null,
    refreshKey = null,
    initialSummary = null,
    initialYear = new Date().getFullYear(),
  }: {
    context: PluginContext;
    timeZone?: string | null;
    refreshKey?: unknown;
    initialSummary?: AnnualUsageSummary | null;
    initialYear?: number;
  } = $props();

  const ipc = createHostClient(untrack(() => context));

  let selectedYear = $state(untrack(() => initialSummary?.year ?? initialYear));
  let customHandle = $state(untrack(() => initialSummary?.defaultHandle ?? ""));
  let handleEdited = $state(false);
  let summary = $state<AnnualUsageSummary | null>(untrack(() => initialSummary));
  let revision = $state<string | null>(null);
  let loadedQueryKey = $state<string>("");
  let loading = $state(untrack(() => initialSummary === null));
  let refreshing = $state(false);
  let exporting = $state(false);
  let error = $state("");
  let exportNotice = $state<{ ok: boolean; text: string } | null>(null);
  let updatedAt = $state<string | null>(untrack(() => (initialSummary ? new Date().toISOString() : null)));
  let hoveredCell = $state<AnnualHeatmapCell | null>(null);
  let hoveredHour = $state<number | null>(null);
  let hoveredModelIdx = $state<number | null>(null);
  let hoveredMonth = $state<number | null>(null);
  let mounted = $state(false);
  let inFlight: Promise<void> | null = null;
  let queued = false;
  let forceQueued = false;
  // 多设备局域网汇总状态
  let peers = $state<LanPeerInfo[]>([]);
  let peersDialog = $state<HTMLDialogElement>();
  let peerName = $state("");
  let peerHost = $state("");
  let peerPort = $state(47830);
  let peerToken = $state("");
  let peerBusy = $state(false);
  let peerError = $state("");
  let peerProbeMap = $state<Record<string, LanPeerProbeResult | null>>({});
  let probingPeerId = $state<string | null>(null);
  const queryKey = $derived(JSON.stringify([selectedYear, timeZone ?? ""]));
  const matchesQuery = $derived(loadedQueryKey === queryKey || (!mounted && summary?.year === selectedYear));
  const peerStatuses = $derived(matchesQuery ? summary?.peerStatuses ?? [] : []);
  const mergedDeviceCount = $derived(matchesQuery ? summary?.mergedDeviceCount ?? 1 : 1);
  const hasOfflinePeer = $derived(
    peerStatuses.some(item => item.status === "offline" || item.status === "error"),
  );

  async function loadPeers() {
    try {
      peers = await ipc.lanPeers();
    } catch {
      // 旧宿主或只读夹具无此能力时保持空列表
    }
  }

  function openPeersDialog() {
    peerError = "";
    void loadPeers();
    peersDialog?.showModal();
  }

  async function handleSavePeer(event: SubmitEvent) {
    event.preventDefault();
    if (peerBusy) return;
    peerBusy = true;
    peerError = "";
    try {
      const next = await ipc.saveLanPeer({
        id: null,
        name: peerName.trim(),
        host: peerHost.trim(),
        port: Number(peerPort) || 47830,
        token: peerToken.trim(),
        enabled: true,
      });
      peers = next;
      peerHost = "";
      peerToken = "";
      await loadAnnual(true);
    } catch (cause) {
      peerError = cause instanceof Error ? cause.message : String(cause);
    } finally {
      peerBusy = false;
    }
  }

  async function handleTogglePeer(peer: LanPeerInfo) {
    if (peerBusy) return;
    peerBusy = true;
    peerError = "";
    try {
      peers = await ipc.saveLanPeer({
        id: peer.id,
        name: peer.name,
        host: peer.host,
        port: peer.port,
        token: null,
        enabled: !peer.enabled,
      });
      await loadAnnual(true);
    } catch (cause) {
      peerError = cause instanceof Error ? cause.message : String(cause);
    } finally {
      peerBusy = false;
    }
  }

  async function handleRemovePeer(id: string) {
    if (peerBusy) return;
    peerBusy = true;
    peerError = "";
    try {
      peers = await ipc.removeLanPeer(id);
      await loadAnnual(true);
    } catch (cause) {
      peerError = cause instanceof Error ? cause.message : String(cause);
    } finally {
      peerBusy = false;
    }
  }

  async function handleTestPeer(id: string) {
    if (probingPeerId) return;
    probingPeerId = id;
    peerError = "";
    try {
      const result = await ipc.testLanPeer(id, selectedYear, timeZone);
      peerProbeMap = { ...peerProbeMap, [id]: result };
    } catch (cause) {
      peerProbeMap = {
        ...peerProbeMap,
        [id]: {
          ok: false,
          serverName: null,
          eventCount: null,
          message: cause instanceof Error ? cause.message : String(cause),
        },
      };
    } finally {
      probingPeerId = null;
    }
  }
  const availableYears = $derived(
    summary?.availableYears?.length ? summary.availableYears : [selectedYear],
  );
  const model = $derived(matchesQuery && summary ? buildAnnualCardModel(summary, customHandle) : null);
  // 报告到达只追加一轮检查，不取消正在返回的同条件数据。
  function loadAnnual(force: boolean): Promise<void> {
    queued = true;
    forceQueued ||= force;
    if (!inFlight) {
      inFlight = Promise.resolve().then(async () => {
        try {
          while (mounted && queued) {
            const full = forceQueued;
            queued = forceQueued = false;
            await queryAnnual(full);
          }
        } finally {
          inFlight = null;
        }
      });
    }
    return inFlight;
  }
  async function queryAnnual(force: boolean) {
    const key = queryKey;
    const known = !force && loadedQueryKey === key ? (revision ?? undefined) : undefined;
    if (!summary || loadedQueryKey !== key) loading = true;
    error = "";
    try {
      const response = await ipc.usageAnnual(selectedYear, timeZone, null, known);
      if (!mounted || key !== queryKey) return;
      if (response.kind === "changed") {
        if (response.summary.year !== selectedYear) throw new Error("返回的统计年份不匹配");
        summary = response.summary;
        if (!handleEdited && !customHandle && response.summary.defaultHandle) {
          customHandle = response.summary.defaultHandle;
        }
        revision = response.revision;
        loadedQueryKey = key;
        updatedAt = new Date().toISOString();
      } else {
        if (!known || !summary || loadedQueryKey !== key) throw new Error("缺少年度数据，请重新刷新");
        revision = response.revision;
        loadedQueryKey = key;
        if (!updatedAt) updatedAt = new Date().toISOString();
      }
    } catch (cause) {
      if (!mounted || key !== queryKey) return;
      error = cause instanceof Error ? cause.message : String(cause);
    } finally {
      if (mounted && key === queryKey) loading = false;
    }
  }

  $effect(() => {
    const _key = queryKey;
    const _refresh = refreshKey;
    if (mounted) untrack(() => {
      if (!refreshing || loadedQueryKey !== queryKey) void loadAnnual(false);
    });
  });

  onMount(() => {
    mounted = true;
    let disposed = false;
    let unlistenRefresh: (() => void) | null = null;
    void loadPeers();
    void (async () => {
      try {
        const stop = await ipc.onRefresh(() => {
          if (!disposed && !refreshing) void loadAnnual(true);
        });
        if (disposed) stop();
        else unlistenRefresh = stop;
      } catch {
        // 部分测试或隔离环境未注册 refresh 事件时忽略
      }
    })();
    return () => {
      mounted = false;
      disposed = true;
      unlistenRefresh?.();
    };
  });

  async function handleManualRefresh() {
    if (refreshing) return;
    refreshing = true;
    exportNotice = null;
    error = "";
    try {
      await ipc.refresh();
      await loadAnnual(true);
    } catch (cause) {
      error = `刷新失败：${cause instanceof Error ? cause.message : String(cause)}`;
    } finally {
      refreshing = false;
    }
  }

  async function handleDownloadImage() {
    if (!model || exporting || loading || error) return;
    const selectedModel = model;
    const exportKey = queryKey;
    exporting = true;
    exportNotice = null;
    try {
      const pngBase64 = renderAnnualCardToPngBase64(selectedModel);
      try {
        const savedPath = await ipc.exportUsageImage(pngBase64, selectedModel.year);
        if (queryKey !== exportKey) return;
        exportNotice = { ok: true, text: `已保存高清图片至：${savedPath}` };
      } catch (hostErr) {
        if (queryKey !== exportKey) return;
        // 若在纯浏览器隔离验收环境（无宿主文件导出实现），降级为浏览器直接下载
        const message = hostErr instanceof Error ? hostErr.message : String(hostErr);
        if (message.includes("不支持") || message.includes("API")) {
          const link = document.createElement("a");
          link.href = `data:image/png;base64,${pngBase64}`;
          link.download = `QuotaNest-Annual-${model.year}.png`;
          link.click();
          exportNotice = { ok: true, text: `已触发浏览器下载 QuotaNest-Annual-${model.year}.png` };
        } else {
          throw hostErr;
        }
      }
    } catch (cause) {
      exportNotice = {
        ok: false,
        text: `导出失败：${cause instanceof Error ? cause.message : String(cause)}`,
      };
    } finally {
      exporting = false;
    }
  }

  function badgeGlyph(icon: "star" | "diamond" | "moon" | "bolt" | "triangle"): string {
    switch (icon) {
      case "star":
        return "✦";
      case "diamond":
        return "◆";
      case "moon":
        return "☾";
      case "bolt":
        return "⚡";
      case "triangle":
        return "▲";
    }
  }

  const sparklinePath = $derived.by(() => {
    if (!model) return { line: "", area: "", peakX: 0, peakY: 0 };
    const w = 88;
    const h = 30;
    const pts = model.hourlyNormalized.map((v, i) => ({
      x: (i / 23) * w,
      y: h - Math.max(0.06, v) * h,
    }));
    const line = pts.map((p, i) => `${i === 0 ? "M" : "L"}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(" ");
    const area = `${line} L${w},${h} L0,${h} Z`;
    const peak = pts[model.peakHourIndex] ?? pts[0];
    return { line, area, peakX: peak.x, peakY: peak.y };
  });

  const activeModelRing = $derived.by(() => {
    if (!model || model.modelShares.length === 0) return null;
    return model.modelShares[hoveredModelIdx ?? 0] ?? model.modelShares[0];
  });
  const activeMonthDetail = $derived.by(() => {
    if (!model || hoveredMonth === null) return null;
    return model.monthlyEvolution.find(item => item.month === hoveredMonth) ?? null;
  });

  function splitMixedRuns(text: string): { text: string; latin: boolean }[] {
    const runs: { text: string; latin: boolean }[] = [];
    const regex = /[A-Za-z0-9]+/g;
    let last = 0;
    for (const match of text.matchAll(regex)) {
      const idx = match.index ?? 0;
      if (idx > last) runs.push({ text: text.slice(last, idx), latin: false });
      runs.push({ text: match[0], latin: true });
      last = idx + match[0].length;
    }
    if (last < text.length) runs.push({ text: text.slice(last), latin: false });
    return runs;
  }
</script>

<section class="annual-page" aria-label="年度 Token 总结">
  <div class="annual-toolbar">
    <div class="toolbar-left">
      <div class="year-tabs" role="group" aria-label="选择统计年份">
        {#each availableYears as yr}
          <button
            type="button"
            class:selected={selectedYear === yr}
            aria-pressed={selectedYear === yr}
            onclick={() => {
              selectedYear = yr;
              exportNotice = null;
            }}
          >
            {yr} 年
          </button>
        {/each}
      </div>
      <label class="handle-input">
        <span>署名</span>
        <input
          type="text"
          maxlength="24"
          aria-label="卡片署名"
          value={customHandle}
          oninput={event => {
            handleEdited = true;
            customHandle = (event.currentTarget as HTMLInputElement).value;
          }}
          placeholder="默认电脑用户名"
        />
      </label>
      <span class="live-status" title="本机采集有新 Token 入账时自动增量刷新">
        <i class="live-dot" aria-hidden="true"></i>
        {error ? "同步失败" : !matchesQuery ? "同步中" : "实时同步"}{matchesQuery && updatedAt ? ` · ${clockLabel(updatedAt, true, timeZone) ?? ""}` : ""}
      </span>
    </div>
    <div class="toolbar-right">
      <button
        type="button"
        class="toolbar-btn"
        class:has-warn={hasOfflinePeer}
        title="配置局域网内的其他 QuotaNest 设备，自动去重合并多设备年度用量"
        onclick={openPeersDialog}
      >
        <Icon name="computer" size={15} />
        {mergedDeviceCount > 1
          ? `已合并 ${mergedDeviceCount} 台设备`
          : peers.length > 0
            ? `多设备 (${peers.length})`
            : "合并其他设备"}
      </button>
      <button
        type="button"
        class="toolbar-btn"
        disabled={refreshing || loading}
        aria-busy={refreshing}
        onclick={() => void handleManualRefresh()}
      >
        <span class:spinning={refreshing}><Icon name="refresh" size={15} /></span>
        {refreshing ? "刷新中…" : "手动刷新"}
      </button>
      <button
        type="button"
        class="toolbar-btn primary-gold"
        disabled={!model || exporting || loading || !!error}
        aria-busy={exporting}
        onclick={() => void handleDownloadImage()}
      >
        <Icon name="download" size={15} />
        {exporting ? "生成图片中…" : "下载高清图片"}
      </button>
    </div>
  </div>

  {#if error}
    <div class="annual-alert" role="alert">
      <span>{error}</span>
      <button type="button" onclick={() => void loadAnnual(true)}>重试</button>
    </div>
  {/if}

  {#if exportNotice}
    <div class="annual-notice" class:is-error={!exportNotice.ok} role="status">
      <span>{exportNotice.text}</span>
      <button type="button" aria-label="关闭提示" onclick={() => (exportNotice = null)}>
        <Icon name="close" size={14} />
      </button>
    </div>
  {/if}

  {#if peerStatuses.length > 0}
    <div class="peer-status-bar" aria-label="局域网设备同步状态">
      <span class="peer-bar-label">多设备汇总：本机</span>
      {#each peerStatuses as ps (ps.id)}
        <span
          class="peer-chip"
          class:is-online={ps.status === "online"}
          class:is-cached={ps.status === "cached"}
          class:is-offline={ps.status === "offline" || ps.status === "error"}
          title={ps.error ?? `${ps.host}:${ps.port} · 已合并 ${ps.eventCount.toLocaleString("en-US")} 条记录`}
        >
          <i aria-hidden="true"></i>
          {ps.name}
          {#if ps.status === "online"}
            · {ps.eventCount.toLocaleString("en-US")} 条
          {:else if ps.status === "cached"}
            · 缓存 ({ps.eventCount.toLocaleString("en-US")} 条)
          {:else}
            · {ps.error ?? "离线"}
          {/if}
        </span>
      {/each}
    </div>
  {/if}

  {#if loading && !model}
    <div class="annual-loading" role="status">正在汇总 {selectedYear} 年度账本数据…</div>
  {:else if model}
    <div class="card-stage">
      <article class="almanac-card" aria-label={`${model.year} 年度 Token 汇总卡片`}>
        <!-- Header -->
        <header class="almanac-head">
          <div class="head-left">
            <div class="eyebrow">
              <span class="eyebrow-dot" aria-hidden="true"></span>
              ARCHIVED · LOCAL ONLY · QUOTANEST
            </div>
            <h2 class="almanac-title" aria-label={`${model.year} 年度 Token 汇总`}>
              <span class="title-year">{model.year}</span><span class="title-zh">年度</span><span class="title-latin">Token</span><span class="title-zh">汇总</span>
            </h2>
            <p class="date-range">{model.dateRangeLabel}</p>
          </div>
          <div class="head-right">
            <div class="nameplate">
              <span class="serial">{model.serialTag}</span>
              <strong class="persona" aria-label={model.personaTitle}>
                {#each splitMixedRuns(model.personaTitle) as run}
                  <span class:mixed-latin={run.latin}>{run.text}</span>
                {/each}
              </strong>
            </div>
            <div class="seal" aria-label={`${model.year} ${model.sealSubtitle}`}>
              <span class="seal-year">{model.year}</span>
              <strong class="seal-main">{model.sealSubtitle}</strong>
              <span class="seal-brand">QUOTANEST</span>
            </div>
          </div>
        </header>

        <!-- 5 枚成就徽章 -->
        <div class="badge-row" role="list" aria-label="年度成就徽章">
          {#each model.badges as badge}
            <span class="badge-pill" role="listitem">
              <span class="badge-icon" aria-hidden="true">{badgeGlyph(badge.icon)}</span>
              <span>{badge.text}</span>
            </span>
          {/each}
        </div>

        <!-- 主体左右分栏 -->
        <div class="almanac-grid">
          <!-- 左栏大卡 -->
          <section class="card-panel hero-panel" aria-label="年度总 Token 消耗">
            <h3 class="panel-label">年度总 Token 消耗</h3>
            <div class="hero-figure">
              <strong class="hero-num">{model.heroNumber}</strong>
              <span class="hero-unit">
                {#if model.heroUnit.includes(" ")}
                  {@const [zhUnit, latinUnit] = model.heroUnit.split(" ")}
                  <span class="hero-unit-zh">{zhUnit}</span><span class="hero-unit-latin">{latinUnit}</span>
                {:else}
                  <span class="hero-unit-latin">{model.heroUnit}</span>
                {/if}
              </span>
            </div>
            <div class="fun-pill">{model.funComparison}</div>

            <div class="breakdown-bar" aria-hidden="true">
              {#if model.breakdownShares.input > 0}
                <span class="seg-input" style:width={`${model.breakdownShares.input}%`}></span>
              {/if}
              {#if model.breakdownShares.cacheRead > 0}
                <span class="seg-cache-read" style:width={`${model.breakdownShares.cacheRead}%`}></span>
              {/if}
              {#if model.breakdownShares.output > 0}
                <span class="seg-output" style:width={`${model.breakdownShares.output}%`}></span>
              {/if}
              {#if model.breakdownShares.cacheWrite > 0}
                <span class="seg-cache-write" style:width={`${model.breakdownShares.cacheWrite}%`}></span>
              {/if}
            </div>

            <div class="breakdown-grid">
              <div class="b-item">
                <span><i class="dot dot-input"></i>输入</span>
                <strong>{model.inputLabel}</strong>
              </div>
              <div class="b-item">
                <span><i class="dot dot-output"></i>输出</span>
                <strong>{model.outputLabel}</strong>
              </div>
              <div class="b-item">
                <span><i class="dot dot-cache-read"></i>缓存读取</span>
                <strong>{model.cacheReadLabel}</strong>
              </div>
              <div class="b-item">
                <span><i class="dot dot-cache-write"></i>缓存写入</span>
                <strong>{model.cacheWriteLabel}</strong>
              </div>
            </div>

            <div class="cost-box">
              <div class="cost-left">
                <span class="cost-title">等效 API 估值（USD）</span>
                <strong class="cost-value">{model.estimatedCostLabel}</strong>
              </div>
              <div class="cost-right">
                <span class="cost-green">缓存命中 {model.cacheHitRatePct}</span>
                <span class="cost-green">估算省下 {model.cacheSavedLabel}</span>
                <span class="cost-note">
                  {model.hasUnpricedModels ? "基于本地价目估算（部分未定价）" : "基于本地价目估算"}
                </span>
              </div>
            </div>
          </section>

          <!-- 右栏 2x2 小卡（与左侧年度总 Token 卡片等高） -->
          <div class="right-col">
            <div class="mini-grid">
              <section class="card-panel mini-card">
                <h3 class="panel-label">并肩天数与连击</h3>
                <div class="mini-value"><strong>{model.activeDays}</strong><span>天</span></div>
                <p class="mini-sub">最长连续打卡 <b>{model.longestStreakDays} 天</b></p>
                <p class="mini-sub mono">首次启用 {model.firstDayLabel}</p>
              </section>

              <section class="card-panel mini-card">
                <h3 class="panel-label">对话与交锋</h3>
                <div class="mini-value"><strong>{model.sessionCountLabel}</strong><span>次</span></div>
                <p class="mini-sub">共 <b>{model.turnCountLabel} 轮</b> 往返</p>
                <p class="mini-sub">平均每次 {model.avgTurnsPerSessionLabel} 轮</p>
              </section>

              <section class="card-panel mini-card night-card">
                <h3 class="panel-label">夜战与作息峰值</h3>
                <div class="mini-value night-value">
                  <strong>{model.allNighterCount}</strong><span>通宵 · 连熬</span>
                  <strong class="night-sub-num">{model.longestLateNightStreak}</strong><span>夜</span>
                </div>
                <div class="night-bottom">
                  <div>
                    <p class="mini-sub">00–05h 占 <b>{model.lateNightShareLabel}</b></p>
                    <p class="mini-sub">
                      {hoveredHour !== null && summary
                        ? `${String(hoveredHour).padStart(2, "0")}:00 · ${formatZhPart(summary.hourlyTokens[hoveredHour] ?? 0)}`
                        : `峰值时段 ${model.peakHourLabel}`}
                    </p>
                  </div>
                  <svg
                    class="sparkline"
                    viewBox="0 0 88 30"
                    role="img"
                    aria-label="24 小时活跃曲线"
                    onpointerleave={() => (hoveredHour = null)}
                  >
                    <path d={sparklinePath.area} fill="rgba(230, 194, 122, 0.14)" />
                    <path d={sparklinePath.line} fill="none" stroke="#e6c27a" stroke-width="1.6" />
                    <circle cx={sparklinePath.peakX} cy={sparklinePath.peakY} r="2.8" fill="#e6c27a" />
                    {#each model.hourlyNormalized as _, hr}
                      <rect
                        role="presentation"
                        x={(hr / 24) * 88}
                        y="0"
                        width={88 / 24}
                        height="30"
                        fill="transparent"
                        onpointerenter={() => (hoveredHour = hr)}
                      />
                    {/each}
                  </svg>
                </div>
              </section>

              <section class="card-panel mini-card">
                <h3 class="panel-label">巅峰与最长专注</h3>
                <div class="mini-value">
                  <strong>{model.longestFocusValue}</strong><span>{model.longestFocusUnit}</span>
                </div>
                <p class="mini-sub mono">{model.longestFocusWindowLabel}</p>
                <p class="mini-sub">巅峰单日 <b>{model.peakDayTokensLabel}</b></p>
              </section>
            </div>
          </div>
        </div>

        <!-- 独立整行宽卡：年度搭档与模型用量占比 -->
        <section class="card-panel partner-card partner-full">
          <h3 class="panel-label">年度搭档 · 最偏爱 Agent 与模型用量占比</h3>
          <div class="partner-split">
            <div class="vendor-bars">
              {#each model.vendors.slice(0, 4) as v}
                <div class="vendor-row">
                  <span class="vendor-name" title={v.name}>
                    <i style:background={v.color}></i>{v.name}
                  </span>
                  <span class="vendor-track">
                    <span style:width={`${Math.max(3, v.sharePct)}%`} style:background={v.color}></span>
                  </span>
                  <span class="vendor-pct">{v.sharePct}%</span>
                </div>
              {:else}
                <p class="mini-sub">暂无来源分布记录</p>
              {/each}
            </div>
            <div class="partner-divider" aria-hidden="true"></div>
            <div class="model-donut-wrap">
              {#if model.modelShares.length > 0}
                <div class="model-ring" role="group" aria-label="模型占比环形图" onpointerleave={() => (hoveredModelIdx = null)}>
                  <svg viewBox="0 0 100 100" role="img" aria-label="各模型年度 Token 用量占比环形图">
                    <circle class="ring-track" cx="50" cy="50" r="38" />
                    {#each model.modelShares as item, idx}
                      {@const offset = model.modelShares.slice(0, idx).reduce((s, x) => s + x.sharePct, 0)}
                      {@const isSingle = model.modelShares.length === 1}
                      {@const span = isSingle ? 100 : Math.max(0.8, item.sharePct - 1.1)}
                      <circle
                        role="presentation"
                        class="ring-seg"
                        class:dimmed={hoveredModelIdx !== null && hoveredModelIdx !== idx}
                        cx="50"
                        cy="50"
                        r="38"
                        pathLength="100"
                        stroke={item.color}
                        stroke-dasharray={isSingle ? undefined : `${span} ${100 - span}`}
                        stroke-dashoffset={isSingle ? undefined : -offset}
                        transform="rotate(-90 50 50)"
                        onpointerenter={() => (hoveredModelIdx = idx)}
                      />
                    {/each}
                  </svg>
                  {#if activeModelRing}
                    <div class="ring-center">
                      <strong>{activeModelRing.sharePct.toFixed(0)}%</strong>
                      <span>{hoveredModelIdx !== null ? formatZhPart(activeModelRing.totalTokens) : "主力"}</span>
                    </div>
                  {/if}
                </div>
                <div class="model-legend" role="list" aria-label="模型占比图例" onpointerleave={() => (hoveredModelIdx = null)}>
                  {#each model.modelShares as item, idx}
                    <div
                      role="presentation"
                      class="model-legend-row"
                      class:active={hoveredModelIdx === idx}
                      title={`${item.name} · ${formatZhPart(item.totalTokens)} Token (${item.sharePct}%)`}
                      onpointerenter={() => (hoveredModelIdx = idx)}
                    >
                      <span class="model-legend-name">
                        <i style:background={item.color}></i>{item.name}
                      </span>
                      <span class="model-legend-pct">{item.sharePct}%</span>
                    </div>
                  {/each}
                </div>
              {:else}
                <p class="mini-sub">暂无模型分布记录</p>
              {/if}
            </div>
          </div>
        </section>

        <!-- 独立整行宽卡：月度模型演进（100% 占比堆叠条 + 各月主力模型比例） -->
        <section class="card-panel monthly-panel" aria-label="月度模型演进">
          <div class="monthly-head">
            <h3 class="panel-label">月度模型演进 · 各月主力模型占比</h3>
            <span class="monthly-hint">
              {#if activeMonthDetail}
                {activeMonthDetail.hoverSummary}
              {:else}
                100% 占比分布 · 悬停查看各月构成
              {/if}
            </span>
          </div>
          <div
            class="monthly-grid"
            role="list"
            aria-label="1 至 12 月主力模型占比"
            onpointerleave={() => (hoveredMonth = null)}
          >
            {#each [model.monthlyEvolution.slice(0, 6), model.monthlyEvolution.slice(6, 12)] as half}
              <div class="monthly-col">
                {#each half as item (item.month)}
                  <div
                    role="presentation"
                    class="month-row"
                    class:is-empty={!item.active}
                    class:is-hovered={hoveredMonth === item.month}
                    title={item.hoverSummary}
                    onpointerenter={() => (hoveredMonth = item.month)}
                  >
                    <span class="month-label">{item.label}</span>
                    <div class="month-bar" aria-hidden="true">
                      {#if item.active}
                        {#each item.segments as seg}
                          {#if seg.sharePct >= 0.4}
                            <span
                              style:width={`${seg.sharePct}%`}
                              style:background={seg.color}
                            ></span>
                          {/if}
                        {/each}
                      {/if}
                    </div>
                    {#if item.active && item.topModel}
                      <span class="month-top-name">
                        <i style:background={item.topModelColor}></i>{item.topModel}
                      </span>
                      <span class="month-top-pct">{item.topModelSharePct}%</span>
                    {:else}
                      <span class="month-top-empty">—</span>
                      <span class="month-top-pct is-muted"></span>
                    {/if}
                  </div>
                {/each}
              </div>
            {/each}
          </div>
        </section>

        <!-- 全年点阵热力图 -->
        <section class="card-panel heatmap-panel" aria-label="全年 Token 点阵年历">
          <div class="heatmap-head">
            <h3>{model.heatmapTitle}</h3>
            <div class="heatmap-legend">
              {#if hoveredCell && !hoveredCell.outside}
                <span class="heatmap-hover">
                  {hoveredCell.day} · {formatZhPart(hoveredCell.totalTokens)} Token
                </span>
              {/if}
              <span>低</span>
              {#each [0, 1, 2, 3, 4, 5] as lv}
                <i class="h-cell" data-level={lv}></i>
              {/each}
              <span>巅峰日</span>
            </div>
          </div>
          <div
            class="heatmap-grid"
            style={`--weeks:${model.heatmapWeeks}`}
            role="group"
            aria-label="全年每日 Token 热力矩阵"
            onpointerleave={() => (hoveredCell = null)}
          >
            {#each model.heatmapCells as cell}
              <span
                role="presentation"
                class="h-cell"
                class:outside={cell.outside}
                data-level={cell.level}
                title={cell.outside ? "" : `${cell.day} · ${formatZhPart(cell.totalTokens)} Token`}
                onpointerenter={() => (hoveredCell = cell)}
              ></span>
            {/each}
          </div>
        </section>

        <!-- Footer -->
        <footer class="almanac-footer">
          <div class="quote">
            <p aria-label={model.quoteLine1}>
              {#each splitMixedRuns(model.quoteLine1) as run}
                <span class:mixed-latin={run.latin}>{run.text}</span>
              {/each}
            </p>
            <p aria-label={model.quoteLine2}>
              <span class="quote-indent" aria-hidden="true">“</span>{#each splitMixedRuns(model.quoteLine2) as run}
                <span class:mixed-latin={run.latin}>{run.text}</span>
              {/each}
            </p>
          </div>
          <div class="footer-meta">
            <strong>QUOTANEST · {model.year}</strong>
            <span>{model.footerMeta}</span>
            <small>不含对话正文与项目路径</small>
          </div>
        </footer>
      </article>
    </div>
  {/if}

  <dialog bind:this={peersDialog} class="peers-dialog" aria-labelledby="peers-dialog-title">
    <div class="peers-dialog-head">
      <div>
        <h2 id="peers-dialog-title">局域网多设备年度汇总</h2>
        <p>实时拉取同局域网内其他 QuotaNest 设备的脱敏年度记录，按事件指纹自动去重合并（不含对话正文与路径）。</p>
      </div>
      <button type="button" class="icon-close" aria-label="关闭窗口" onclick={() => peersDialog?.close()}>
        <Icon name="close" size={16} />
      </button>
    </div>

    {#if peerError}
      <p class="peers-error" role="alert">{peerError}</p>
    {/if}

    <div class="peers-list">
      {#each peers as peer (peer.id)}
        {@const live = peerStatuses.find(item => item.id === peer.id)}
        {@const probe = peerProbeMap[peer.id]}
        <div class="peer-item">
          <label class="peer-toggle">
            <input
              type="checkbox"
              checked={peer.enabled}
              disabled={peerBusy}
              onchange={() => void handleTogglePeer(peer)}
            />
            <div>
              <strong>{peer.name}</strong>
              <span class="peer-addr">{peer.host}:{peer.port}</span>
              {#if live}
                <small class="peer-live" class:is-err={live.status === "offline" || live.status === "error"}>
                  {live.status === "online"
                    ? `在线 · 已合并 ${live.eventCount.toLocaleString("en-US")} 条`
                    : live.status === "cached"
                      ? `使用缓存 · ${live.error ?? ""}`
                      : live.error ?? "离线"}
                </small>
              {/if}
              {#if probe}
                <small class="peer-probe" class:is-err={!probe.ok}>{probe.message}</small>
              {/if}
            </div>
          </label>
          <div class="peer-actions">
            <button
              type="button"
              disabled={probingPeerId !== null || peerBusy}
              onclick={() => void handleTestPeer(peer.id)}
            >
              {probingPeerId === peer.id ? "测试中…" : "测试"}
            </button>
            <button
              type="button"
              class="danger-btn"
              disabled={peerBusy}
              onclick={() => void handleRemovePeer(peer.id)}
            >
              移除
            </button>
          </div>
        </div>
      {:else}
        <p class="peers-empty">暂未添加局域网设备，当前仅统计本机账本。</p>
      {/each}
    </div>

    <form class="peer-form" onsubmit={handleSavePeer}>
      <h3>添加局域网设备</h3>
      <div class="peer-form-grid">
        <label>
          <span>设备名称</span>
          <input type="text" required maxlength="40" bind:value={peerName} placeholder="如 Office-PC" />
        </label>
        <label>
          <span>局域网 IP / 主机名</span>
          <input type="text" required bind:value={peerHost} placeholder="如 192.168.1.100" />
        </label>
        <label>
          <span>端口</span>
          <input type="number" min="1" max="65535" required bind:value={peerPort} />
        </label>
      </div>
      <label class="peer-token-field">
        <span>配对令牌（见目标设备 ~/.quotanest/config.json 中的 token）</span>
        <input type="password" required bind:value={peerToken} placeholder="粘贴目标设备的 24 位配对令牌" />
      </label>
      <div class="peer-form-actions">
        <button type="button" onclick={() => peersDialog?.close()}>关闭</button>
        <button type="submit" class="primary-gold" disabled={peerBusy}>
          {peerBusy ? "保存并合并中…" : "添加并立即汇总"}
        </button>
      </div>
    </form>
  </dialog>
</section>

<style>
  .annual-page {
    display: flex;
    flex-direction: column;
    gap: 14px;
    padding-bottom: 18px;
  }
  .annual-toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    padding: 10px 14px;
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--dash-panel);
  }
  .toolbar-left,
  .toolbar-right {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }
  .year-tabs {
    display: inline-flex;
    padding: 3px;
    gap: 3px;
    border-radius: 8px;
    border: 1px solid var(--line);
    background: var(--bg);
  }
  .year-tabs button {
    border: 0;
    border-radius: 6px;
    padding: 5px 11px;
    font-size: 12px;
    background: transparent;
    color: var(--fg-muted);
    cursor: pointer;
  }
  .year-tabs button.selected {
    background: var(--dash-panel);
    color: var(--fg);
    font-weight: 600;
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
  }
  .handle-input {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--fg-muted);
  }
  .handle-input input {
    width: 132px;
    padding: 5px 9px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font-size: 12px;
  }
  .live-status {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11.5px;
    color: var(--fg-muted);
  }
  .live-dot {
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #22c55e;
    box-shadow: 0 0 8px rgba(34, 197, 94, 0.7);
  }
  .toolbar-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 7px 13px;
    border-radius: 7px;
    border: 1px solid var(--line);
    background: var(--bg);
    color: var(--fg);
    font-size: 12px;
    font-weight: 500;
    cursor: pointer;
  }
  .toolbar-btn:hover:not(:disabled) {
    background: var(--hover);
  }
  .toolbar-btn:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .toolbar-btn.primary-gold {
    background: var(--accent-button, #0a59f7);
    border-color: var(--accent-button, #0a59f7);
    color: var(--accent-on-button, #ffffff);
    font-weight: 600;
  }
  .toolbar-btn.primary-gold:hover:not(:disabled) {
    background: var(--accent-button, #0a59f7);
    filter: brightness(1.08);
  }
  .spinning {
    display: inline-flex;
    animation: annual-spin 0.9s linear infinite;
  }
  @keyframes annual-spin {
    to {
      transform: rotate(360deg);
    }
  }
  .annual-alert,
  .annual-notice {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 9px 13px;
    border-radius: 8px;
    font-size: 12px;
    border: 1px solid var(--line);
    background: var(--action-bg);
  }
  .annual-alert,
  .annual-notice.is-error {
    color: var(--danger);
  }
  .annual-notice button,
  .annual-alert button {
    border: 1px solid var(--line);
    background: var(--dash-panel);
    color: inherit;
    border-radius: 6px;
    padding: 3px 9px;
    font-size: 11px;
    cursor: pointer;
  }
  .annual-loading {
    padding: 72px 24px;
    text-align: center;
    color: var(--fg-muted);
    border: 1px dashed var(--line);
    border-radius: 14px;
  }

  /* 卡片舞台：无论浅深色主题，年鉴卡片本体保持黑金典藏质感 */
  .card-stage {
    display: flex;
    justify-content: center;
    padding: 4px 0 8px;
  }
  .almanac-card {
    width: 100%;
    max-width: 980px;
    box-sizing: border-box;
    padding: 34px 36px 28px;
    border-radius: 22px;
    color: #efe9dc;
    background: #0c0b09;
    border: 1px solid rgba(218, 178, 108, 0.28);
    box-shadow:
      0 22px 60px rgba(0, 0, 0, 0.35),
      inset 0 0 0 1px rgba(255, 245, 224, 0.05);
    display: flex;
    flex-direction: column;
    gap: 18px;
  }

  /* Header */
  .almanac-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 18px;
    flex-wrap: wrap;
  }
  .eyebrow {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-family: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
    font-size: 11.5px;
    letter-spacing: 0.16em;
    color: #77ba9d;
    margin-bottom: 8px;
  }
  .eyebrow-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: #34d399;
    box-shadow: 0 0 8px rgba(52, 211, 153, 0.85);
  }
  .almanac-title {
    margin: 0;
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    font-size: clamp(26px, 3.2vw, 38px);
    line-height: 1.15;
    font-family: "Songti SC", "STSong", "Noto Serif SC", "PingFang SC", Georgia, serif;
    font-weight: 600;
    color: #f3eee2;
    letter-spacing: 0.01em;
  }
  .title-year {
    font-family: "SF Pro Display", "PingFang SC", -apple-system, sans-serif;
    font-size: 1.18em;
    line-height: 1;
    font-weight: 700;
    color: #e6c27a;
    margin-right: 0.22em;
    transform: translateY(0.095em);
  }
  .title-zh {
    display: inline-block;
  }
  .title-latin {
    display: inline-block;
    font-size: 1.18em;
    line-height: 1;
    margin-inline: 0.18em;
    transform: translateY(0.095em);
  }
  .mixed-latin {
    display: inline-block;
    font-family: "Songti SC", "STSong", "Noto Serif SC", Georgia, serif;
    font-size: 1.16em;
    font-weight: 500;
    line-height: 1;
    transform: translateY(0.09em);
  }
  .quote-indent {
    visibility: hidden;
    user-select: none;
  }
  .date-range {
    margin: 8px 0 0;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 13.5px;
    color: #8a8174;
    letter-spacing: 0.04em;
  }
  .head-right {
    display: flex;
    align-items: center;
    gap: 14px;
  }
  .nameplate {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 4px;
    min-width: 186px;
    padding: 11px 18px;
    border-radius: 10px;
    background: rgba(24, 21, 16, 0.85);
    border: 1px solid rgba(218, 178, 108, 0.3);
  }
  .serial {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 11px;
    letter-spacing: 0.08em;
    color: #c9a667;
  }
  .persona {
    font-family: "Songti SC", "STSong", "Noto Serif SC", serif;
    font-size: 15.5px;
    font-weight: 600;
    color: #f1eadb;
  }
  .seal {
    width: 78px;
    height: 78px;
    border-radius: 50%;
    flex: none;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 2px;
    background: #18140e;
    border: 1.5px solid rgba(218, 178, 108, 0.72);
    box-shadow: inset 0 0 0 4px rgba(20, 17, 12, 0.9), inset 0 0 0 5px rgba(218, 178, 108, 0.34);
  }
  .seal-year {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 9.5px;
    color: #d9b46c;
    letter-spacing: 0.06em;
  }
  .seal-main {
    font-family: "Songti SC", "STSong", "Noto Serif SC", serif;
    font-size: 12.5px;
    color: #f0d394;
    font-weight: 600;
  }
  .seal-brand {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 7.5px;
    color: #b89656;
    letter-spacing: 0.1em;
  }

  /* 徽章 */
  .badge-row {
    display: flex;
    flex-wrap: wrap;
    gap: 9px;
  }
  .badge-pill {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    padding: 5px 13px 5px 7px;
    border-radius: 999px;
    background: rgba(22, 20, 17, 0.92);
    border: 1px solid rgba(218, 178, 108, 0.16);
    font-size: 12px;
    color: #dcd3c2;
  }
  .badge-icon {
    width: 19px;
    height: 19px;
    border-radius: 50%;
    display: grid;
    place-items: center;
    background: rgba(218, 178, 108, 0.12);
    color: #e6be71;
    font-size: 10.5px;
  }

  /* 主体双列 */
  .almanac-grid {
    display: grid;
    grid-template-columns: minmax(348px, 0.88fr) minmax(0, 1.12fr);
    gap: 14px;
    align-items: stretch;
  }
  .card-panel {
    background: rgba(20, 18, 16, 0.94);
    border: 1px solid rgba(255, 245, 224, 0.09);
    border-radius: 14px;
    padding: 18px 20px;
    min-width: 0;
  }
  .panel-label {
    margin: 0 0 12px;
    font-size: 12.5px;
    font-weight: 500;
    color: #9d9486;
  }

  /* 左栏 Hero（紧凑高度，与右侧 2x2 小卡齐平） */
  .hero-panel {
    display: flex;
    flex-direction: column;
    padding: 16px 18px;
  }
  .hero-figure {
    display: flex;
    align-items: baseline;
    gap: 8px;
    margin: 0 0 10px;
  }
  .hero-num {
    font-size: clamp(42px, 4.4vw, 52px);
    line-height: 1;
    font-weight: 750;
    font-variant-numeric: tabular-nums;
    color: #e6c27a;
    transform: translateY(0.055em);
  }
  .hero-unit {
    display: inline-flex;
    align-items: baseline;
    gap: 0.22em;
    font-family: "Songti SC", "STSong", "Noto Serif SC", serif;
    font-size: 18.5px;
    color: #e8e1d3;
  }
  .hero-unit-latin {
    display: inline-block;
    font-size: 1.16em;
    line-height: 1;
    transform: translateY(0.09em);
  }
  .fun-pill {
    padding: 6px 11px;
    border-radius: 8px;
    background: rgba(29, 26, 22, 0.96);
    border: 1px solid rgba(255, 245, 224, 0.08);
    font-size: 11.5px;
    color: #bdb4a4;
    margin-bottom: 12px;
  }
  .breakdown-bar {
    display: flex;
    gap: 3px;
    height: 7px;
    border-radius: 999px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.06);
    margin-bottom: 11px;
  }
  .breakdown-bar span {
    display: block;
    height: 100%;
    border-radius: 999px;
    min-width: 4px;
  }
  .seg-input,
  .dot-input {
    background: #5b8ef4;
  }
  .seg-cache-read,
  .dot-cache-read {
    background: #34d399;
  }
  .seg-output,
  .dot-output {
    background: #f59e56;
  }
  .seg-cache-write,
  .dot-cache-write {
    background: #a78bfa;
  }
  .breakdown-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 6px 18px;
    margin-bottom: 12px;
  }
  .b-item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    font-size: 12px;
  }
  .b-item > span {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    color: #9d9486;
  }
  .b-item strong {
    color: #efe9dc;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .dot {
    display: inline-block;
    width: 8px;
    height: 8px;
    border-radius: 2.5px;
    flex: none;
  }

  .cost-box {
    margin-top: auto;
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 11px 14px;
    border-radius: 10px;
    background: #1b1711;
    border: 1px solid rgba(218, 178, 108, 0.28);
  }
  .cost-left {
    display: flex;
    flex-direction: column;
    gap: 5px;
    min-width: 0;
  }
  .cost-title {
    font-size: 11px;
    color: #a39887;
    white-space: nowrap;
  }
  .cost-value {
    font-size: 25px;
    line-height: 1.1;
    font-weight: 750;
    color: #e6c27a;
    font-variant-numeric: tabular-nums;
  }
  .cost-right {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 4px;
    text-align: right;
    flex: none;
  }
  .cost-green {
    font-size: 11.5px;
    font-weight: 550;
    color: #3ddba0;
    white-space: nowrap;
  }
  .cost-note {
    font-size: 10.5px;
    color: #857d70;
  }

  /* 右栏 2x2 小卡撑满与左栏等高 */
  .right-col {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .mini-grid {
    flex: 1;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    grid-auto-rows: 1fr;
    gap: 12px;
  }
  .mini-card {
    padding: 15px 17px;
    display: flex;
    flex-direction: column;
    justify-content: center;
  }
  .mini-value {
    display: flex;
    align-items: baseline;
    gap: 5px;
    margin-bottom: 9px;
  }
  .mini-value strong {
    font-size: 26px;
    line-height: 1.1;
    font-weight: 750;
    color: #f4efe4;
    font-variant-numeric: tabular-nums;
  }
  .mini-value span {
    font-size: 13px;
    color: #a39a8c;
  }
  .night-sub-num {
    font-size: 22px !important;
  }
  .mini-sub {
    margin: 2px 0 0;
    font-size: 11.5px;
    color: #9a9183;
    line-height: 1.45;
  }
  .mini-sub b {
    color: #ebe4d5;
    font-weight: 600;
  }
  .mini-sub.mono {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 11px;
  }
  .night-bottom {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 8px;
  }
  .sparkline {
    width: 84px;
    height: 30px;
    flex: none;
    overflow: visible;
  }

  /* 独立整行搭档宽卡（左 Agent 条 + 右模型环形图与完整图例） */
  .partner-card {
    padding: 16px 20px 18px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .partner-split {
    display: grid;
    grid-template-columns: minmax(220px, 0.72fr) 1px minmax(0, 1.28fr);
    gap: 20px;
    align-items: center;
  }
  .partner-divider {
    width: 1px;
    height: 100%;
    min-height: 92px;
    background: rgba(255, 245, 224, 0.08);
  }
  .vendor-bars {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .vendor-row {
    display: grid;
    grid-template-columns: 86px minmax(0, 1fr) 38px;
    align-items: center;
    gap: 10px;
    font-size: 12.5px;
  }
  .vendor-name {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    color: #e6dfd1;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .vendor-name i {
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 50%;
    flex: none;
  }
  .vendor-track {
    height: 7px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.06);
    overflow: hidden;
  }
  .vendor-track > span {
    display: block;
    height: 100%;
    border-radius: inherit;
  }
  .vendor-pct {
    text-align: right;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 12px;
    color: #c8c0b1;
  }
  .model-donut-wrap {
    display: flex;
    align-items: center;
    gap: 20px;
    min-width: 0;
  }
  .model-ring {
    position: relative;
    width: 102px;
    height: 102px;
    flex: none;
  }
  .model-ring svg {
    width: 100%;
    height: 100%;
    display: block;
  }
  .ring-track {
    fill: none;
    stroke: rgba(255, 255, 255, 0.06);
    stroke-width: 11;
  }
  .ring-seg {
    fill: none;
    stroke-width: 11;
    transition: opacity 120ms ease;
    cursor: pointer;
  }
  .ring-seg.dimmed {
    opacity: 0.32;
  }
  .ring-center {
    position: absolute;
    inset: 18px;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    pointer-events: none;
    text-align: center;
  }
  .ring-center strong {
    font-size: 16px;
    line-height: 1.1;
    font-weight: 700;
    color: #f2ece0;
    font-variant-numeric: tabular-nums;
  }
  .ring-center span {
    font-size: 10px;
    color: #9a9183;
    margin-top: 2px;
    white-space: nowrap;
  }
  .model-legend {
    flex: 1;
    min-width: 0;
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 4px 18px;
  }
  .model-legend-row {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: 8px;
    font-size: 11.5px;
    padding: 2px 5px;
    border-radius: 5px;
    cursor: default;
  }
  .model-legend-row.active {
    background: rgba(255, 245, 224, 0.06);
  }
  .model-legend-name {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    color: #dfd7c8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .model-legend-name i {
    display: inline-block;
    width: 7px;
    height: 7px;
    border-radius: 2px;
    flex: none;
  }
  .model-legend-pct {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 12px;
    color: #c8c0b1;
    font-variant-numeric: tabular-nums;
    text-align: right;
    min-width: 40px;
  }

  /* 月度模型演进宽卡（左 1-6 月 / 右 7-12 月） */
  .monthly-panel {
    padding: 16px 20px 18px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .monthly-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
  }
  .monthly-hint {
    font-size: 11.5px;
    color: #9a9183;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
  }
  .monthly-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px 26px;
  }
  .monthly-col {
    display: flex;
    flex-direction: column;
    gap: 7px;
  }
  .month-row {
    display: grid;
    grid-template-columns: 32px minmax(0, 1fr) minmax(112px, 0.92fr) 36px;
    align-items: center;
    gap: 10px;
    padding: 2px 5px;
    border-radius: 5px;
    font-size: 11.5px;
  }
  .month-row.is-hovered {
    background: rgba(255, 245, 224, 0.05);
  }
  .month-label {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 11.5px;
    color: #a9a091;
    font-variant-numeric: tabular-nums;
  }
  .month-row.is-empty .month-label {
    color: #5e584e;
  }
  .month-bar {
    height: 7px;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.05);
    overflow: hidden;
    display: flex;
    gap: 1px;
  }
  .month-bar > span {
    display: block;
    height: 100%;
    min-width: 2px;
  }
  .month-top-name {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: #dfd7c8;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .month-top-name i {
    display: inline-block;
    width: 6.5px;
    height: 6.5px;
    border-radius: 2px;
    flex: none;
  }
  .month-top-empty {
    color: #5e584e;
  }
  .month-top-pct {
    text-align: right;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 11.5px;
    color: #c8c0b1;
    font-variant-numeric: tabular-nums;
  }
  .month-top-pct.is-muted {
    color: #5e584e;
  }

  /* 全年热力图 */
  .heatmap-panel {
    padding: 16px 20px 18px;
  }
  .heatmap-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  .heatmap-head h3 {
    margin: 0;
    font-size: 13px;
    font-weight: 550;
    color: #e6dfd1;
  }
  .heatmap-legend {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    color: #8a8174;
  }
  .heatmap-hover {
    margin-right: 10px;
    color: #edd08b;
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
  }
  .heatmap-grid {
    display: grid;
    grid-template-rows: repeat(7, minmax(0, 1fr));
    grid-auto-flow: column;
    grid-template-columns: repeat(var(--weeks), minmax(0, 1fr));
    gap: 3.5px;
  }
  .h-cell {
    display: block;
    width: 100%;
    aspect-ratio: 1;
    border-radius: 3px;
    background: #171c1a;
  }
  .heatmap-legend .h-cell {
    width: 9px;
    height: 9px;
  }
  .h-cell.outside {
    background: rgba(255, 255, 255, 0.025);
  }
  .h-cell[data-level="1"] {
    background: #164236;
  }
  .h-cell[data-level="2"] {
    background: #1f7158;
  }
  .h-cell[data-level="3"] {
    background: #2eb486;
  }
  .h-cell[data-level="4"] {
    background: #58e2b0;
  }
  .h-cell[data-level="5"] {
    background: #f5d48a;
    box-shadow: 0 0 8px rgba(245, 212, 138, 0.65);
  }

  /* Footer */
  .almanac-footer {
    padding-top: 16px;
    border-top: 1px dashed rgba(218, 178, 108, 0.2);
    display: flex;
    justify-content: space-between;
    align-items: flex-end;
    gap: 16px;
    flex-wrap: wrap;
  }
  .quote p {
    margin: 0;
    font-family: "Songti SC", "STSong", "Noto Serif SC", serif;
    font-size: 15px;
    line-height: 1.75;
    color: #e0d8c8;
  }
  .footer-meta {
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: 3px;
    text-align: right;
  }
  .footer-meta strong {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 12px;
    letter-spacing: 0.08em;
    color: #c9a667;
  }
  .footer-meta span {
    font-size: 11px;
    color: #8a8174;
  }
  .footer-meta small {
    font-size: 10.5px;
    color: #6c655a;
  }

  .toolbar-btn.has-warn {
    border-color: #d97706;
  }
  .peer-status-bar {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding: 7px 12px;
    border-radius: 8px;
    border: 1px solid var(--line);
    background: var(--dash-panel);
    font-size: 11.5px;
    color: var(--fg-muted);
  }
  .peer-bar-label {
    font-weight: 600;
    color: var(--fg);
  }
  .peer-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 9px;
    border-radius: 999px;
    background: var(--bg);
    border: 1px solid var(--line);
  }
  .peer-chip i {
    display: inline-block;
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: #9ca3af;
  }
  .peer-chip.is-online i {
    background: #22c55e;
  }
  .peer-chip.is-cached i {
    background: #eab308;
  }
  .peer-chip.is-offline i {
    background: #ef4444;
  }
  .peers-dialog {
    width: min(560px, 92vw);
    padding: 20px 22px;
    border-radius: 14px;
    border: 1px solid var(--line);
    background: var(--bg, #ffffff);
    color: var(--fg);
    box-shadow: 0 20px 50px rgba(0, 0, 0, 0.35);
  }
  .peers-dialog::backdrop {
    background: rgba(0, 0, 0, 0.45);
  }
  .peers-dialog-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 12px;
    margin-bottom: 14px;
  }
  .peers-dialog-head h2 {
    margin: 0;
    font-size: 16px;
  }
  .peers-dialog-head p {
    margin: 5px 0 0;
    font-size: 12px;
    color: var(--fg-muted);
    line-height: 1.5;
  }
  .icon-close {
    border: 1px solid var(--line);
    background: var(--bg);
    color: var(--fg);
    border-radius: 6px;
    padding: 5px;
    cursor: pointer;
  }
  .peers-error {
    margin: 0 0 12px;
    padding: 8px 10px;
    border-radius: 7px;
    background: var(--action-bg);
    color: var(--danger);
    font-size: 12px;
  }
  .peers-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
    margin-bottom: 16px;
  }
  .peers-empty {
    margin: 0;
    padding: 14px;
    text-align: center;
    font-size: 12px;
    color: var(--fg-muted);
    border: 1px dashed var(--line);
    border-radius: 8px;
  }
  .peer-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--line);
    border-radius: 8px;
    background: var(--bg);
  }
  .peer-toggle {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    cursor: pointer;
    min-width: 0;
  }
  .peer-toggle > div {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .peer-addr {
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 11px;
    color: var(--fg-muted);
  }
  .peer-live,
  .peer-probe {
    font-size: 11px;
    color: #16a34a;
  }
  .peer-live.is-err,
  .peer-probe.is-err {
    color: var(--danger);
  }
  .peer-actions {
    display: flex;
    gap: 6px;
    flex: none;
  }
  .peer-actions button,
  .peer-form-actions button {
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 5px 11px;
    background: var(--dash-panel);
    color: var(--fg);
    font-size: 12px;
    cursor: pointer;
  }
  .peer-actions .danger-btn {
    color: var(--danger);
  }
  .peer-form {
    padding-top: 14px;
    border-top: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .peer-form h3 {
    margin: 0;
    font-size: 13px;
  }
  .peer-form-grid {
    display: grid;
    grid-template-columns: 1fr 1.2fr 88px;
    gap: 8px;
  }
  .peer-form label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11.5px;
    color: var(--fg-muted);
  }
  .peer-form input {
    padding: 6px 9px;
    border: 1px solid var(--line);
    border-radius: 6px;
    background: var(--bg);
    color: var(--fg);
    font-size: 12px;
  }
  .peer-form-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    margin-top: 4px;
  }
  .peer-form-actions .primary-gold {
    background: var(--accent-button, #0a59f7);
    border-color: var(--accent-button, #0a59f7);
    color: var(--accent-on-button, #ffffff);
    font-weight: 600;
  }
  .peer-form-actions .primary-gold:hover:not(:disabled) {
    filter: brightness(1.08);
  }

  @media (max-width: 900px) {
    .almanac-card {
      padding: 22px 18px;
    }
    .almanac-grid {
      grid-template-columns: 1fr;
    }
  }
</style>
