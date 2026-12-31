<script lang="ts">
  import { tick } from "svelte";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import { menuBarPreview, setMenuBarOrder, type MenuPreview } from "./ipc";
  import { headings, moveColumn, shownColumns } from "./lib/menu-order";
  import { isMac, menuLabel, type SettingsPanel } from "./lib/settings-plugins";

  let { settings, panels, spacing, saving, save }: {
    settings: DesktopSettings; panels: SettingsPanel[]; spacing: number; saving: boolean;
    save: (command: () => Promise<DesktopSettings>) => Promise<void>;
  } = $props();
  let preview = $state<MenuPreview>();
  let failure = $state(false);
  let clock = $state("");
  let drag = $state<{ from: number; to: number; pointer: number }>();
  let announcement = $state("");
  const active = $derived(preview ? shownColumns(preview) : []);
  const icon = $derived(!isMac || settings.preferences.notch.showMenuBarIcon);
  const summary = $derived(settings.preferences.menuBarSummary);
  $effect(() => {
    settings; panels;
    let disposed = false;
    let busy = false;
    async function update() {
      if (busy || document.hidden) return;
      busy = true;
      clock = new Date().toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit", hour12: false });
      try {
        const value = await menuBarPreview();
        if (!disposed) { preview = value; failure = false; }
      } catch { if (!disposed) { failure = true; preview = undefined; } }
      finally { busy = false; }
    }
    void update();
    const interval = setInterval(update, 2000);
    document.addEventListener("visibilitychange", update);
    return () => { disposed = true; clearInterval(interval); document.removeEventListener("visibilitychange", update); };
  });

  async function move(from: number, to: number) {
    if (saving || !preview || from === to || !active.includes(to) || !active.includes(from)) return;
    const order = moveColumn(preview, from, to);
    await save(() => setMenuBarOrder(order));
    if (settings.preferences.menuBarOrder?.every((id, i) => id === order[i]) && preview) {
      preview = { ...preview, order };
      await tick();
      announcement = headings[from] + " 已移至第 " + (active.indexOf(from) + 1) + " 位";
    }
  }
  function key(event: KeyboardEvent, id: number) {
    const index = active.indexOf(id);
    const offset = ["ArrowLeft", "ArrowUp"].includes(event.key) ? -1 : ["ArrowRight", "ArrowDown"].includes(event.key) ? 1 : 0;
    if (!offset) return;
    event.preventDefault();
    void move(id, active[index + offset]);
  }
  function start(event: PointerEvent, id: number) {
    if (saving || event.button !== 0 || !event.isPrimary) return;
    (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    drag = { from: id, to: id, pointer: event.pointerId };
  }
  function hover(event: PointerEvent) {
    if (!drag || drag.pointer !== event.pointerId) return;
    const target = document.elementFromPoint(event.clientX, event.clientY)?.closest<HTMLElement>("[data-column]");
    drag.to = target ? Number(target.dataset.column) : drag.from;
  }
  function finish(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.pointer) return;
    hover(event);
    void move(drag.from, drag.to);
    drag = undefined;
  }
</script>

<div class="landscape" aria-label={menuLabel + "预览"}>
  <svg viewBox="0 0 960 100" preserveAspectRatio="none" aria-hidden="true">
    <path fill="#8abbe3" d="M0 35L180 74L270 53L365 69L472 45L596 69L710 48L780 60L890 29L960 44V100H0Z"/>
    <path fill="#438bc1" d="M0 45Q100 45 235 75T485 67T750 64T960 48V100H0Z"/>
    <path fill="#296d94" d="M0 67C168 22 277 132 490 85S721 80 832 56Q900 36 960 45V100H0Z"/>
    <path fill="#184f71" d="M0 70Q136 56 239 100H0ZM715 100Q815 89 870 70T960 60V100Z"/>
  </svg>
  <div class="bar">
    <b>QuotaNest</b><span class="menus">文件　 编辑　 视图</span>
    <div class="strip" style:gap={spacing + "px"}>
      {#if !icon}<span>菜单栏图标已隐藏</span>
      {:else}
        {#if !summary || !active.length}<span class="mark" aria-label="QuotaNest"></span>{/if}
        {#if failure}<span>预览暂不可用</span>
        {:else if preview && summary}
          {#each active as id (id)}
            <div class="metric">
              {#if id === 7}
                {#if preview.mask & 128}<small>↑ {preview.values[7]}</small>{/if}
                {#if preview.mask & 256}<small>↓ {preview.values[8]}</small>{/if}
              {:else}
                {@const level = id === 9 ? (preview.levels >> 8) & 3 : id < 4 ? (preview.levels >> (2 * id)) & 3 : 0}
                <small>{headings[id]}</small><b class:warning={level === 1} class:empty={level === 2}>{preview.values[id]}</b>
              {/if}
            </div>
          {/each}
        {/if}
      {/if}
    </div>
    <b>{clock}</b>
  </div>
  <strong>{menuLabel}预览</strong>
</div>
<div class="order" data-setting="order" role="group" aria-label="显示顺序">
  <b>显示顺序</b>
  {#if !summary}<span>开启常驻摘要后可调整顺序</span>
  {:else if failure}<span>读取失败，正在重试…</span>
  {:else if !preview}<span>正在读取…</span>
  {:else}
    {#each active as id, index (id)}
      <button type="button" data-column={id} aria-label={headings[id] + "，第 " + (index + 1) + " 位，方向键移动"}
        aria-disabled={saving} title="拖动或使用方向键调整顺序" class:target={drag?.to === id} class:moving={drag?.from === id}
        onkeydown={event => key(event, id)} onpointerdown={event => start(event, id)} onpointermove={hover}
        onpointerup={finish} onlostpointercapture={() => drag = undefined} onpointercancel={() => drag = undefined}>
        <i aria-hidden="true"></i>{headings[id]}
      </button>
    {:else}<span>在下方选择要显示的项目</span>{/each}
  {/if}
  <span role="status" class="sr">{announcement}</span>
</div>

<style>
  .landscape { position: relative; height: 106px; border-radius: 12px; overflow: hidden; background: linear-gradient(160deg,#97ccee,#e5f2fa); color: #12253e; font-size: 13px; }
  svg { position: absolute; inset: 0; width: 100%; height: 100%; }
  .bar { position: relative; display: flex; gap: 22px; align-items: center; height: 48px; padding: 0 20px; background: #f3fbffdb; white-space: nowrap; }
  .strip { margin-left: auto; display: flex; min-width: 0; align-items: center; overflow-x: auto; scrollbar-width: thin; }
  .mark { position: relative; width: 20px; height: 20px; border: 2.5px solid; border-radius: 50%; margin-right: 5px; flex: none; }
  .mark::after { content: ""; position: absolute; width: 9px; height: 2px; right: -4px; bottom: 1px; transform: rotate(45deg); background: currentColor; }
  .metric { text-align: center; font-variant-numeric: tabular-nums; line-height: 15px; min-width: max-content; }
  .warning { color: #c06500; }
  .empty { color: #e03a34; }
  small { display: block; font-size: 11px; font-weight: 550; }
  strong { position: absolute; left: 20px; bottom: 16px; color: white; font-size: 12px; }
  .order { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; margin: 16px 0 0; min-height: 32px; }
  .order b { margin-right: 10px; font-size: 13px; }
  .order span { font-size: 12px; color: var(--fg-muted); }
  .order button { display: flex; gap: 7px; align-items: center; border: 1px solid var(--rim); border-radius: 7px; padding: 6px 10px; font-size: 12px; font-weight: 550; color: var(--fg); background: var(--surface); touch-action: none; user-select: none; cursor: grab; }
  .order button:hover, .order button.target { border-color: var(--accent); background: var(--settings-brand-soft); color: var(--accent); }
  .order button.moving { cursor: grabbing; opacity: .65; }
  i { width: 8px; height: 12px; background: radial-gradient(circle, var(--fg-dim) 1px, transparent 1.4px) 0 0 / 4px 4px; }
  .sr { position: absolute; clip-path: inset(50%); }
  @container settings-pane (max-width: 760px) { .menus { display: none; } }
  @media (prefers-color-scheme: dark) { .landscape { background: #254061; color: #f3f7ff; } .bar { background: #111b2de8; } svg { opacity: .65; } }
</style>
