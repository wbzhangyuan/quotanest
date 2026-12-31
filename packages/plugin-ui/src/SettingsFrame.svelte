<script lang="ts">
  import { onMount, untrack, type Snippet } from "svelte";
  import type { PluginContext } from "../../plugin-sdk/src";
  import { createHostClient } from "../../plugin-sdk/src/host";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  let { context, children }: { context: PluginContext; children: Snippet<[DesktopSettings, boolean, (task: () => Promise<DesktopSettings>) => Promise<void>]> } = $props();
  const client = createHostClient(untrack(() => context));
  let settings = $state<DesktopSettings | null>(null);
  let loading = $state(true); let saving = $state(false); let error = $state(""); let saved = $state(false);
  let revision = 0; let disposed = false;
  async function load() {
    const version = ++revision; loading = true; error = "";
    try { const next = await client.desktopSettings(); if (!disposed && version === revision) settings = next; }
    catch (cause) { if (!disposed && version === revision) error = String(cause); }
    finally { if (!disposed) loading = false; }
  }
  async function save(task: () => Promise<DesktopSettings>) {
    if (saving || disposed) return;
    saving = true; saved = false; error = "";
    try { const next = await task(); if (!disposed) { revision++; settings = next; saved = true; } }
    catch (cause) { if (!disposed) error = String(cause); }
    finally { if (!disposed) saving = false; }
  }
  onMount(() => {
    let off: (() => void) | undefined;
    void (async () => {
      try {
        const stop = await client.onDesktopSettings(next => { if (!disposed) { revision++; settings = next; } });
        if (disposed) { stop(); return; } off = stop;
      } catch (cause) { if (!disposed) error = String(cause); }
      if (!disposed) await load();
    })();
    return () => { disposed = true; revision++; off?.(); };
  });
</script>
{#if settings}{@render children(settings, saving, save)}
{:else if loading}<p role="status">正在读取设置…</p>{/if}
{#if context.contribution.slot === "settings"}<div class="feedback" role="status">{saving ? "正在保存…" : saved ? "已保存" : ""}</div>{/if}
{#if error}<p class="error" role="alert">{error}</p>{#if !settings}<button disabled={loading} onclick={() => void load()}>重新读取</button>{/if}{/if}
<style>.feedback { color: var(--fg-dim); font-size: 12px; margin-top: 14px; } .error { color: var(--danger); font-size: 12px; } button { color: var(--fg); background: var(--surface); border: 1px solid var(--line); border-radius: 6px; padding: 7px 12px; }</style>
