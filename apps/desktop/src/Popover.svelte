<script lang="ts">
  // 托盘弹窗保留头部、窗口尺寸及公共操作，业务卡片由插件贡献点提供。
  import { onMount } from "svelte";
  import type { UnlistenFn } from "@tauri-apps/api/event";

  import Actions from "./Actions.svelte";
  import Header from "./Header.svelte";
  import PluginSlots from "./PluginSlots.svelte";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import { initialSnapshot } from "./lib/initial-snapshot";
  import * as ipc from "./ipc";

  let status = $state<ipc.DesktopStatus | null>(null);
  let settings = $state<DesktopSettings | null>(null);
  const timeZone = $derived(settings?.preferences.timeZone ?? null);
  let error = $state<string | null>(null);
  let pending = $state<string | null>(null);
  const busy = $derived(pending !== null);

  let root = $state<HTMLElement | null>(null);
  let contentEl = $state<HTMLElement | null>(null);
  let contentInner = $state<HTMLElement | null>(null);
  let requestFit: ((force?: boolean) => void) | null = null;

  const runtime = $derived(status?.runtime ?? null);
  const started = $derived(runtime?.started ?? false);


  function fail(what: string, cause: unknown): void {
    error = `${what}：${cause instanceof Error ? cause.message : String(cause)}`;
  }

  async function act(what: string, command: () => Promise<void>): Promise<void> {
    if (busy) return;
    pending = what;
    error = null;
    try {
      await command();
    } catch (cause) {
      fail(what, cause);
    } finally {
      pending = null;
    }
  }

  onMount(() => {
    const statuses = initialSnapshot<ipc.DesktopStatus>(next => { status = next; });
    const unlisten: UnlistenFn[] = [];
    // `listen` 是异步的：组件可能在某一个 resolve 之前就被卸载，那时清理函数
    // 早已跑过、`unlisten` 还是空的，于是那个订阅永远摘不掉——弹窗每开关一次
    // 就多攒一个，回调还会往已经没人看的状态里写。resolve 回来先问一句卸载没有。
    let disposed = false;
    const keep = (off: UnlistenFn): void => {
      if (disposed) {
        off();
      } else {
        unlisten.push(off);
      }
    };
    let settingsVersion = 0;
    const loadSettings = async () => {
      const version = ++settingsVersion;
      try {
        const next = await ipc.desktopSettings();
        if (!disposed && version === settingsVersion) settings = next;
      } catch (cause) { if (!disposed) fail("读取显示设置", cause); }
    };

    void (async () => {
      try {
        keep(await ipc.onDesktopSettings((next) => { settingsVersion++; settings = next; }));
        keep(await ipc.onWindowFocus(() => { void loadSettings(); requestFit?.(true); }));
        keep(await ipc.onPopoverShown((maxHeight) => { ipc.applyPopoverMaxHeight(maxHeight); requestFit?.(true); }));
        keep(await ipc.onStatus(statuses.accept));
      } catch (cause) {
        fail("订阅事件", cause);
      }

      await loadSettings();

      await statuses.load(ipc.status, cause => fail("取状态", cause));
    })();

    return () => {
      disposed = true;
      statuses.dispose();
      for (const off of unlisten) {
        off();
      }
      unlisten.length = 0;
    };
  });

  // 窗口高度按自然内容走：Agent 数与每家额度行数都由报告决定，配置里写死会留白或截断。
  // `.popover` 受 `min(100vh, --popover-max-height)` 约束确保顶栏与底栏永不裁切，
  // 因此用 `root + content 溢出量` 测量自然高度，并在切屏／聚焦时强制按目标屏幕重算。
  $effect(() => {
    const element = root;
    const content = contentEl;
    const inner = contentInner;
    if (element === null) {
      return;
    }

    let applied = 0;
    let frame = 0;
    let fitting = false;
    let pendingForce = false;
    let disposed = false;

    const measureDesiredHeight = (): number => {
      const boxHeight = element.getBoundingClientRect().height;
      const overflow = content ? Math.max(0, content.scrollHeight - content.clientHeight) : 0;
      return Math.ceil(boxHeight + overflow);
    };

    // 下一帧再调整原生窗口，避免在 ResizeObserver 通知中改变布局形成循环。
    const schedule = (force = false): void => {
      if (disposed) return;
      if (force) pendingForce = true;
      if (frame === 0) {
        frame = requestAnimationFrame(() => {
          frame = 0;
          void fit();
        });
      }
    };
    const fit = async (): Promise<void> => {
      if (disposed || fitting) return;
      const force = pendingForce;
      pendingForce = false;
      const height = measureDesiredHeight();
      if (height <= 0 || (!force && height === applied)) return;
      fitting = true;
      try {
        await ipc.fitWindowHeight(height);
        applied = height;
      } catch (cause) {
        // 失败不阻断采集，也不在同一高度上持续重试。
        applied = height;
        console.error("调整弹窗高度失败", cause);
      } finally {
        fitting = false;
        const latest = measureDesiredHeight();
        if (!disposed && (pendingForce || (latest > 0 && Math.abs(latest - applied) > 1))) {
          schedule();
        }
      }
    };

    requestFit = schedule;
    const observer = new ResizeObserver(() => schedule());
    observer.observe(element);
    if (inner) observer.observe(inner);
    schedule(true);
    return () => {
      disposed = true;
      if (requestFit === schedule) requestFit = null;
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  });
</script>

<div class="popover" bind:this={root}>
  <Header {busy} {pending} onSettings={() => void act("设置", ipc.openSettings)} />

  {#if error}
    <p class="error">{error}</p>
  {/if}

  <div class="content" bind:this={contentEl}>
    <div class="content-inner" bind:this={contentInner}>
      {#if settings}<PluginSlots slot="popover" {timeZone}/>{/if}
    </div>
  </div>

  <Actions
    {pending}
    {started}
    {busy}
    onMain={() => void act("打开主界面", ipc.openMain)}
    onRefresh={() => void act("立即刷新", ipc.refresh)}
    onQuit={() => void act("退出", ipc.quit)}
  />
</div>

<style>
  .popover {
    display: flex;
    flex-direction: column;
    max-height: min(100vh, var(--popover-max-height, 720px));
    border: 1px solid var(--rim);
    border-radius: 16px;
    background: var(--popover-bg, var(--surface));
    box-shadow: inset 0 0 0 1px var(--inner-rim);
    overflow: hidden;
  }
  .content {
    flex: 1 1 auto;
    padding: 10px 12px 12px;
    min-height: 0;
    overflow-y: auto;
    scrollbar-width: thin;
  }
  .content-inner {
    display: flex;
    flex-direction: column;
    gap: 9px;
  }
  .error {
    margin: 0 12px;
    padding: 7px 8px;
    font-size: 12px;
    color: var(--danger);
    overflow-wrap: anywhere;
  }
</style>
