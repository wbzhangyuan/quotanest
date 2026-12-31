<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { createClient, type PluginContext } from "../../../packages/plugin-sdk/src";
  import { formatDateTime, type PathsResponse, type RefreshResult } from "./lib/types";

  let { context, timeZone }: { context: PluginContext; timeZone: string | null } = $props();
  const client = createClient(untrack(() => context));

  let info = $state<PathsResponse | null>(null);
  let loading = $state(true);
  let rescanning = $state(false);
  let error = $state("");
  let notice = $state("");

  async function loadPaths() {
    try {
      info = await client.command<PathsResponse>("paths");
      error = "";
    } catch (cause) {
      error = `读取扫描目录状态失败：${cause instanceof Error ? cause.message : String(cause)}`;
    } finally {
      loading = false;
    }
  }

  async function forceRescan() {
    if (rescanning) return;
    rescanning = true;
    error = "";
    notice = "";
    try {
      await client.command<RefreshResult>("refresh", { force: true });
      notice = "已清空缓存并在后台启动全量重扫。";
      await loadPaths();
    } catch (cause) {
      error = `触发全量重扫失败：${cause instanceof Error ? cause.message : String(cause)}`;
    } finally {
      rescanning = false;
    }
  }

  onMount(() => {
    let disposed = false;
    let offChanged: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await client.listen("changed", () => {
          if (!disposed) void loadPaths();
        });
        if (disposed) stop();
        else offChanged = stop;
      } catch {
        // 忽略订阅异常，允许手动重读
      }
      if (!disposed) await loadPaths();
    })();
    return () => {
      disposed = true;
      offChanged?.();
    };
  });

  const skillPaths = $derived((info?.paths ?? []).filter(p => p.kind === "skills"));
  const logPaths = $derived((info?.paths ?? []).filter(p => p.kind === "logs"));
</script>

<section class="su-settings" aria-label={context.contribution.title} aria-busy={loading}>
  {#if error}
    <p class="alert" role="alert">{error}</p>
  {/if}
  {#if notice}
    <p class="notice" role="status">{notice}</p>
  {/if}

  <div class="card">
    <div class="card-head">
      <div>
        <h3>缓存与扫描状态</h3>
        <p class="desc">后台按日志文件修改时间与大小执行增量缓存，不会阻塞主界面响应。</p>
      </div>
      <button
        type="button"
        class="primary-btn"
        disabled={rescanning || info?.scanning}
        aria-busy={rescanning || info?.scanning}
        onclick={() => void forceRescan()}
      >
        {rescanning || info?.scanning ? "正在扫描…" : "清空缓存并全量重扫"}
      </button>
    </div>

    {#if info}
      <dl class="kv-grid">
        <div>
          <dt>运行状态</dt>
          <dd>{info.scanning ? "后台扫描中" : "就绪"}</dd>
        </div>
        <div>
          <dt>已缓存会话文件</dt>
          <dd>{info.cacheEntries.toLocaleString()}</dd>
        </div>
        <div>
          <dt>上次更新</dt>
          <dd>{formatDateTime(info.updatedAt, timeZone)}</dd>
        </div>
        <div class="wide">
          <dt>缓存文件路径</dt>
          <dd class="mono">{info.cachePath}</dd>
        </div>
      </dl>
      {#if info.lastError}
        <p class="alert" role="alert">最近落盘错误：{info.lastError}</p>
      {/if}
    {:else if loading}
      <p class="desc">正在读取状态…</p>
    {/if}
  </div>

  <div class="card">
    <h3>Skill 盘点目录</h3>
    <ul class="path-list">
      {#each skillPaths as item (item.id)}
        <li>
          <div class="path-meta">
            <strong>{item.label}</strong>
            <span class="mono">{item.path}</span>
          </div>
          <span class="pill" class:ok={item.exists}>{item.exists ? "已检测到" : "未检测到"}</span>
        </li>
      {/each}
    </ul>
  </div>

  <div class="card">
    <h3>对话日志目录</h3>
    <ul class="path-list">
      {#each logPaths as item (item.id)}
        <li>
          <div class="path-meta">
            <strong>{item.label}</strong>
            <span class="mono">{item.path}</span>
          </div>
          <span class="pill" class:ok={item.exists}>{item.exists ? "已检测到" : "未检测到"}</span>
        </li>
      {/each}
    </ul>
  </div>
</section>

<style>
  .su-settings {
    display: flex;
    flex-direction: column;
    gap: 14px;
    color: var(--fg);
  }
  .card {
    border: 1px solid var(--line);
    border-radius: 10px;
    background: var(--surface);
    padding: 16px;
  }
  .card-head {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 12px;
  }
  h3 {
    margin: 0 0 6px;
    font-size: 14px;
    font-weight: 700;
  }
  .desc {
    margin: 0;
    font-size: 12px;
    color: var(--fg-dim);
  }
  .primary-btn {
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 7px 12px;
    background: var(--accent-button);
    color: var(--accent-on-button);
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }
  .primary-btn:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .primary-btn:focus-visible {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }
  .kv-grid {
    margin: 0;
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }
  .kv-grid > div {
    padding: 10px 12px;
    border-radius: 7px;
    background: var(--bg);
    border: 1px solid var(--line);
    min-width: 0;
  }
  .kv-grid .wide {
    grid-column: 1 / -1;
  }
  dt {
    font-size: 11px;
    color: var(--fg-dim);
    margin-bottom: 4px;
  }
  dd {
    margin: 0;
    font-size: 13px;
    font-weight: 600;
  }
  .mono {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 11px;
    color: var(--fg-muted);
    overflow-wrap: anywhere;
  }
  .path-list {
    list-style: none;
    margin: 10px 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .path-list li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    padding: 9px 12px;
    border-radius: 7px;
    background: var(--bg);
    border: 1px solid var(--line);
  }
  .path-meta {
    display: flex;
    flex-direction: column;
    gap: 3px;
    min-width: 0;
  }
  .path-meta strong {
    font-size: 12px;
    font-weight: 600;
  }
  .pill {
    flex: none;
    font-size: 11px;
    font-weight: 600;
    padding: 2px 8px;
    border-radius: 999px;
    background: var(--action-bg);
    color: var(--fg-dim);
  }
  .pill.ok {
    background: color-mix(in srgb, var(--token-cache-read, #16836b) 16%, transparent);
    color: var(--token-cache-read, #16836b);
  }
  .alert {
    margin: 0;
    padding: 9px 12px;
    border-radius: 6px;
    background: var(--action-bg);
    color: var(--danger);
    font-size: 12px;
  }
  .notice {
    margin: 0;
    padding: 9px 12px;
    border-radius: 6px;
    background: color-mix(in srgb, var(--token-cache-read, #16836b) 12%, transparent);
    color: var(--token-cache-read, #16836b);
    font-size: 12px;
  }
  @media (max-width: 680px) {
    .kv-grid {
      grid-template-columns: minmax(0, 1fr);
    }
    .path-list li {
      flex-direction: column;
      align-items: flex-start;
    }
  }
</style>
