<script lang="ts">
  import { untrack } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import { onMount } from "svelte";
  import type { NotchPreferences } from "$protocol/NotchPreferences";
  import type { NotchSnapshot } from "$protocol/NotchSnapshot";

  import { notchOptions } from "../../../packages/plugin-ui/src/lib/settings-catalog";

  let { context, options, saving, onsave }: { context: PluginContext; options: NotchPreferences; saving: boolean;
    onsave: (options: NotchPreferences, hidden?: boolean) => Promise<void> } = $props();
  const { notchStatus } = createHostClient(untrack(() => context));
  let status = $state<NotchSnapshot | null>(null);
  let loading = $state(true);
  let error = $state("");
  let revision = 0;
  let disposed = false;
  const busy = $derived(saving || loading);
  async function refresh() {
    const version = ++revision;
    try {
      const next = await notchStatus();
      if (!disposed && version === revision) { status = next; error = ""; }
    } catch (cause) { if (!disposed && version === revision) error = `无法读取显示状态：${String(cause)}`; }
    finally { if (!disposed && version === revision) loading = false; }
  }
  onMount(() => {
    void refresh();
    const timer = setInterval(() => { if (!busy) void refresh(); }, 2500);
    return () => { disposed = true; revision++; clearInterval(timer); };
  });
  async function setHidden() {
    if (!status || busy) return;
    const hidden = !status.hidden;
    await onsave({ ...options, alwaysHide: hidden ? options.alwaysHide : false }, hidden);
    await refresh();
  }
  async function toggle(key: keyof NotchPreferences) {
    await onsave({ ...options, [key]: !options[key] });
    await refresh();
  }
</script>

<section aria-label="隐藏刘海设置" aria-busy={busy}>
  <div class="screen-preview" class:hidden-notch={status?.hidden} aria-hidden="true">
    <div class="screen"><div class="notch"></div><div class="menu"><span>●　文件　编辑</span><span>◉　▰</span></div><div class="desktop"><span>你的 Mac，更完整的一眼</span></div></div><div class="base"></div>
  </div>
  <div class="master" data-setting="notch-hidden">
    <div><h4 id="notch-hidden-label">隐藏 MacBook 刘海</h4><p>将菜单栏和桌面移到刘海下方，恢复完整宽度。</p></div>
    <button class="switch" type="button" role="switch" aria-labelledby="notch-hidden-label" aria-checked={status?.hidden ?? false}
      disabled={busy || !status?.canSwitch} onclick={() => void setHidden()}><span></span></button>
  </div>
  <p class="status" role="status">{loading ? "正在读取内建屏幕…" : status?.supported ? `${status.displayName} · ${status.hidden ? "刘海已隐藏" : "刘海显示中"} · ${status.currentMode}` : status?.platformSupported ? "未检测到支持的 MacBook 内建刘海屏" : "隐藏刘海功能仅在 macOS 上可用"}</p>
  {#if status?.targetMode}<p class="note">{status.hidden ? "恢复" : "隐藏"}后：{status.targetMode}。切换时屏幕会短暂闪烁，关闭后可恢复。</p>{/if}
  {#if status?.supported && !status.canSwitch && !status.error}<p class="note">当前缩放没有可匹配的显示模式，请在系统显示设置中选择其他缩放后重试。</p>{/if}
  {#if status?.error}<p class="error" role="alert">{status.error}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p><button class="retry" disabled={busy} onclick={() => void refresh()}>重新检查</button>{/if}

  {#each ["刘海控制"] as group}
    <h4 class="options-title">{group}</h4>
    <div class="options" role="group" aria-label={group}>
      {#each notchOptions.filter(item => item.group === group) as item}
        <div class="option" data-setting={`notch-${item.key}`}>
          <div><span id={`notch-${item.key}`}>{item.label}</span><p>{item.help}</p></div>
          <button class="switch" type="button" role="switch" aria-labelledby={`notch-${item.key}`}
            aria-checked={options[item.key] ?? false}
            disabled={busy || !status?.platformSupported || item.group === "刘海控制" && !status?.supported}
            onclick={() => void toggle(item.key)}><span></span></button>
        </div>
      {/each}
    </div>
  {/each}
  <p class="note">屏幕模式仅作用于内建屏幕；外接屏幕保持原样。</p>
</section>

<style>
  section { max-width: 740px; }
  .screen-preview { display: flex; flex-direction: column; align-items: center; padding: 20px; background: var(--action-bg); border: 1px solid var(--line); border-radius: 10px; margin-bottom: 20px; }
  .screen { position: relative; width: 240px; height: 148px; border: 5px solid var(--fg-muted); border-radius: 9px; background: var(--surface); overflow: hidden; }
  .notch { position: absolute; top: 0; left: 98px; width: 35px; height: 10px; border-radius: 0 0 4px 4px; background: var(--fg-muted); z-index: 1; }
  .menu { display: flex; justify-content: space-between; padding: 3px 6px; font-size: 7px; background: var(--hover); color: var(--fg-muted); }
  .hidden-notch .menu { margin-top: 10px; }
  .hidden-notch .screen::before { content: ""; display: block; position: absolute; width: 100%; height: 10px; background: var(--fg-muted); }
  .desktop { display: grid; place-items: center; height: 110px; color: var(--fg-dim); font-size: 11px; }
  .base { width: 278px; height: 6px; background: var(--fg-dim); border-radius: 1px 1px 8px 8px; }
  .master, .option { display: flex; justify-content: space-between; align-items: center; gap: 18px; }
  .master h4 { margin: 0 0 5px; font-size: 16px; }
  .master p, .option p { color: var(--fg-dim); font-size: 12px; line-height: 1.6; margin: 3px 0 0; }
  .status { color: var(--fg); font-size: 12px; margin: 15px 0 5px; }
  .options-title { font-size: 13px; color: var(--fg-muted); margin: 25px 0 9px; }
  .options { border: 1px solid var(--line); border-radius: 9px; overflow: hidden; }
  .option { padding: 13px 15px; }
  .option + .option { border-top: 1px solid var(--line); }
  .option span { font-size: 13px; font-weight: 550; }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); cursor: pointer; }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  .switch:disabled { opacity: .5; cursor: default; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  .note, .error { font-size: 12px; line-height: 1.65; color: var(--fg-dim); margin: 8px 0; }
  .error { color: var(--danger); }
  .retry { background: var(--action-bg); color: var(--accent); border: 1px solid var(--line); border-radius: 6px; padding: 7px 12px; }
  @media (max-width: 460px) { .screen-preview { padding-inline: 8px; } .screen { width: 195px; } .notch { left: calc(50% - 17px); } .base { width: 223px; } }
</style>
