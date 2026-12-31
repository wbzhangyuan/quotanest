<script lang="ts">
  import { tick } from "svelte";
  import Icon from "./Icon.svelte";
  import { type createPluginFeed, pluginInspect, pluginInstall, pluginLoadDirectory, pluginSetEnabled, pluginUninstall, pluginOpenDirectory, type PluginInfo } from "./lib/plugins";
  import { pluginDescription, pluginStatus, settingsNavigation } from "./lib/settings-plugins";
  let { feed, plugins, selected, onselect, onopen }: {
    feed: ReturnType<typeof createPluginFeed>;
    plugins: PluginInfo[];
    selected?: PluginInfo;
    onselect: (id?: string) => void;
    onopen: (page: string, pluginId: string) => void;
  } = $props();
  let root: HTMLDivElement;
  let query = $state("");
  let installMenu = $state(false);
  let moreMenu = $state(false);
  let developerOpen = $state(false);
  let installOpen = $state(false);
  const visiblePlugins = $derived(plugins.filter(p => `${p.manifest.name} ${p.manifest.id}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())));
  const navigation = $derived(settingsNavigation(plugins));
  const destinations = $derived(navigation.pages.filter(p =>
    navigation.panels.some(item => item.plugin === selected && item.page === p.id)));
  const selectedId = $derived(selected?.manifest.id);
  $effect(() => { selectedId; moreMenu = false; removing = null; });
  async function navigatePlugin(id?: string) {
    onselect(id);
    await tick();
    root.querySelector<HTMLElement>(".settings-page-heading h1")?.focus({ preventScroll: true });
  }
  function chooseFile() { installMenu = false; if (file) installOpen = true; input.click(); }

  let input: HTMLInputElement; let pending = $state(""); let error = $state(""); let message = $state("");
  let file = $state<File | null>(null); let trusted = $state(false); let removing = $state<string | null>(null);
  let manifest = $state<PluginInfo["manifest"] | null>(null);
  let directory = $state(""); let directoryTrusted = $state(false);
  async function act(label: string, task: () => Promise<unknown>, success = `${label}完成`, installedId?: string) {
    if (pending) return; pending = label; error = ""; message = "";
    try { await task(); await feed.refresh(); if (installedId) onselect(installedId); message = success; }
    catch (cause) { error = String(cause); } finally { pending = ""; }
  }
  async function install() {
    if (!file || !trusted || !manifest || pending) return;
    const selected = file;
    const id = manifest.id;
    await act("安装插件", async () => {
      await pluginInstall(selected.name, Array.from(new Uint8Array(await selected.arrayBuffer())), trusted);
      query = ""; installOpen = false;
      file = null; manifest = null; trusted = false; input.value = "";
    }, "插件已安装并启用", id);
  }
  async function select(event: Event) {
    file = (event.currentTarget as HTMLInputElement).files?.[0] ?? null;
    trusted = false; manifest = null; error = ""; message = "";
    if (!file) return;
    installOpen = true;
    if (!file.name.toLowerCase().endsWith(".qn")) { error = "请选择 .qn 格式的 QuotaNest 插件安装包"; return; }
    if (file.size > 64 * 1024 * 1024) { error = "插件包超过 64 MiB，请选择较小的包"; return; }
    const selected = file;
    pending = "校验插件";
    try {
      const info = await pluginInspect(selected.name, Array.from(new Uint8Array(await selected.arrayBuffer())));
      if (file === selected) manifest = info;
    } catch (cause) { if (file === selected) error = String(cause); }
    finally { if (file === selected) pending = ""; }
  }
  const permissionLabels: Record<string, string> = {
    storage: "插件本地设置", background: "后台运行", "preferences.read": "读取显示偏好",
    "usage.read": "读取额度与聚合用量", "usage.settings": "调整用量显示与预警", "usage.export": "导出用量",
    "calendar.read": "读取系统日历", "calendar.settings": "调整日历显示",
    "system.read": "读取系统指标", "system.settings": "调整系统指标显示",
    "notch.read": "读取刘海与屏幕状态", "notch.control": "控制刘海显示",
    "notifications.read": "读取预警通知状态", "notifications.send": "发送预警通知",
  };
  let installTrigger: HTMLButtonElement;
  let moreTrigger: HTMLButtonElement | undefined = $state();
  function closeMenus(event: KeyboardEvent) {
    if (event.key !== "Escape" || (!installMenu && !moreMenu)) return;
    (installMenu ? installTrigger : moreTrigger)?.focus();
    installMenu = false;
    moreMenu = false;
  }
</script>

<svelte:window onclick={(event) => { if (!(event.target instanceof Element) || !event.target.closest("[data-plugin-menu]")) { installMenu = false; moreMenu = false; } }} onkeydown={closeMenus} />

<div class="plugin-manager" bind:this={root} aria-busy={$feed.loading} data-plugin-settings={selected?.manifest.id}>
  <header class="settings-page-heading">
    <div>
      {#if selected}
        {@const state = pluginStatus(selected)}
        <div class="plugin-title">
          <h1 tabindex="-1">{selected.manifest.name}</h1>
          <span class="settings-badge" class:normal={state === "已启用" || state === "运行中"} class:error={!!selected.error}>{state}</span>
          <span class="version">v{selected.manifest.version}</span>
        </div>
        {#if pluginDescription(selected)}<p>{pluginDescription(selected)}</p>{/if}
      {:else}
        <h1 tabindex="-1">插件管理</h1>
        {#if !$feed.loading && !$feed.error}<p>已安装 {plugins.length} 个插件</p>{/if}
      {/if}
    </div>
    <div class="actions">
      {#if selected}
        {@const plugin = selected}
        <button class="settings-button" onclick={() => void navigatePlugin()}>全部插件</button>
        <button class="settings-button" disabled={!!pending} onclick={() => void act(plugin.enabled && !plugin.error ? "停用插件" : "启用插件", () => pluginSetEnabled(plugin.manifest.id, !plugin.enabled || !!plugin.error))}>{plugin.error ? "重试启用" : plugin.enabled ? "停用" : "启用"}</button>
        <div class="menu-anchor" data-plugin-menu>
          <button class="settings-button more-button" bind:this={moreTrigger} aria-label="更多插件操作" aria-expanded={moreMenu} aria-controls={moreMenu ? "plugin-more-menu" : undefined} disabled={!!pending} onclick={() => { moreMenu = !moreMenu; installMenu = false; }}>···</button>
          {#if moreMenu}
            <div class="menu" id="plugin-more-menu">
              <button onclick={() => { moreMenu = false; moreTrigger?.focus(); void act("打开所在位置", () => pluginOpenDirectory(plugin.manifest.id)); }}>打开所在位置</button>
              <button class="error" onclick={async () => { moreMenu = false; removing = plugin.manifest.id; await tick(); root.querySelector<HTMLButtonElement>(".confirmation .danger-button")?.focus(); }}>卸载插件</button>
            </div>
          {/if}
        </div>
      {/if}
      <div class="menu-anchor" data-plugin-menu>
        <button class="settings-button primary install-trigger" bind:this={installTrigger} aria-expanded={installMenu} aria-controls={installMenu ? "plugin-install-menu" : undefined} disabled={!!pending} onclick={() => { installMenu = !installMenu; moreMenu = false; }}>
          安装插件 <span class="down"><Icon name="chevron" size={13}/></span>
        </button>
        {#if installMenu}
          <div class="menu" id="plugin-install-menu">
            <button onclick={chooseFile}>从本地文件安装…</button>
            <button onclick={async () => { installMenu = false; developerOpen = true; await tick(); root.querySelector<HTMLInputElement>("#plugin-directory")?.focus(); }}>从开发目录加载…</button>
          </div>
        {/if}
      </div>
    </div>
  </header>
  <input bind:this={input} class="file-input" type="file" accept=".qn" aria-label="选择 .qn 插件安装包" tabindex="-1" onchange={select} disabled={!!pending}/>
    {#if installOpen}
      <section class="installer" aria-label="安装插件" aria-busy={!!pending}>
        <div class="panel-heading"><h2>安装本地插件</h2><button class="settings-button" disabled={!!pending} onclick={() => { installOpen = false; installTrigger.focus(); }}>收起</button></div>
        <p>选择下载的 .qn 插件安装包，安装成功后自动启用。插件程序具有本机用户权限。</p>
        <button class="settings-button" disabled={!!pending} onclick={chooseFile}>重新选择文件</button>
        {#if file}<div class="selected"><strong>{file.name}</strong><span>{(file.size / 1024 / 1024).toFixed(1)} MiB</span></div>{/if}
        {#if manifest}<p><strong>{manifest.name}</strong> v{manifest.version}</p>{/if}
        <label class="trust"><input type="checkbox" bind:checked={trusted} disabled={!!pending || !manifest}/>我信任此插件的来源，并允许执行其程序</label>
        <button class="settings-button primary" disabled={!trusted || !manifest || !!pending} onclick={() => void install()}>{pending === "安装插件" ? "正在安装…" : "安装并启用"}</button>
      </section>
    {/if}
    {#if developerOpen}<section class="development" id="plugin-developer" aria-label="开发者选项">
      <div class="panel-heading"><h2>从开发目录加载</h2><button class="settings-button" onclick={() => { developerOpen = false; installTrigger.focus(); }}>收起</button></div>
      <p>填写构建后的插件目录路径，修改源码后需重新构建并加载。</p>
      <label for="plugin-directory">插件目录</label><input id="plugin-directory" type="text" bind:value={directory} disabled={!!pending}/>
      <label class="trust"><input type="checkbox" bind:checked={directoryTrusted} disabled={!!pending}/>我信任此开发目录，并允许执行其程序</label>
      <button class="settings-button" disabled={!!pending || !directory.trim() || !directoryTrusted} onclick={() => void act("加载开发目录", () => pluginLoadDirectory(directory.trim(), directoryTrusted))}>{pending === "加载开发目录" ? "正在加载…" : "加载目录"}</button>
    </section>{/if}
    {#if error || $feed.error || pending || message}<div class="feedback" aria-live="polite">
      {#if error || $feed.error}<p class="error" role="alert">{error || $feed.error}</p>{#if $feed.error}<button class="settings-button" onclick={() => void feed.refresh()}>重新读取</button>{/if}
      {:else}<p role="status">{pending ? `正在${pending}…` : message}</p>{/if}
    </div>{/if}
  {#if selected}
    {@const plugin = selected}
    <article class="plugin-detail">
      {#if plugin.error}<p class="error" role="alert">{plugin.error}</p>{/if}
      {#if removing === plugin.manifest.id}
        <div class="confirmation" role="group" aria-label="确认卸载">
          <p>卸载{plugin.manifest.name}？将停止运行并移除入口，历史与设置保留。</p>
          <button class="settings-button danger-button" disabled={!!pending} onclick={() => void act("卸载插件", async () => { await pluginUninstall(plugin.manifest.id); removing = null; onselect(); })}>确认卸载</button>
          <button class="settings-button" disabled={!!pending} onclick={() => { removing = null; moreTrigger?.focus(); }}>取消</button>
        </div>
      {/if}
      {#if plugin.enabled && !plugin.error}
        <div class="destinations">
          {#each destinations as item (item.id)}
            <button class="settings-button" onclick={() => onopen(item.id, plugin.manifest.id)}>{item.label} <Icon name="chevron" size={13} /></button>
          {:else}
            <p class="empty">此插件没有可调整的设置。</p>
          {/each}
        </div>
      {:else}<p class="empty">启用插件后可调整设置，已保存的设置会保留。</p>{/if}
      {#key plugin.manifest.id}
        <details class="plugin-info">
          <summary>插件信息</summary>
          <dl><dt>版本</dt><dd>v{plugin.manifest.version}</dd><dt>插件标识</dt><dd>{plugin.manifest.id}</dd><dt>权限</dt><dd>{plugin.manifest.permissions.map(p => permissionLabels[p] ?? p).join("、") || "无额外权限"}</dd></dl>
        </details>
      {/key}
    </article>
  {:else if $feed.loading}
    <p class="settings-note" role="status">正在读取插件…</p>
  {:else if plugins.length}
    <label class="plugin-search"><Icon name="search" size={15}/><input type="search" placeholder="搜索插件" aria-label="搜索插件" bind:value={query}/></label>
    <div class="plugin-cards" aria-label="已安装插件">
      {#each visiblePlugins as plugin (plugin.manifest.id)}
        {@const state = pluginStatus(plugin)}
        <button class="plugin-card" onclick={() => void navigatePlugin(plugin.manifest.id)}>
          <span class="plugin-card-title">
            <strong>{plugin.manifest.name}</strong>
            <span class="settings-badge" class:normal={state === "已启用" || state === "运行中"} class:error={!!plugin.error}>{state}</span>
          </span>
          {#if pluginDescription(plugin)}<span>{pluginDescription(plugin)}</span>{/if}
          <span class="plugin-card-footer">v{plugin.manifest.version}<Icon name="chevron" size={13} /></span>
        </button>
      {:else}<p class="empty">没有找到匹配的插件。</p>{/each}
    </div>
  {:else if !$feed.error}
    <p class="empty">尚未安装插件。可选择本地 .qn 文件或从开发目录加载。</p>
  {/if}
</div>

<style>
  .plugin-manager { min-width: 0; }
  .plugin-title, .panel-heading { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .version { color: var(--fg-muted); font-size: 12px; }
  .panel-heading { justify-content: space-between; }
  .panel-heading h2 { margin: 0; font-size: 14px; }
  .actions { display: flex; align-items: center; flex-wrap: wrap; gap: 7px; }
  .actions button { white-space: nowrap; }
  .install-trigger, .down { display: flex; align-items: center; gap: 5px; }
  .down { transform: rotate(90deg); }
  .more-button { min-width: 30px; font-weight: 700; }
  .menu-anchor { position: relative; }
  .menu { position: absolute; z-index: 2; right: 0; top: calc(100% + 5px); min-width: 156px; padding: 4px; background: var(--surface); border: 1px solid var(--rim); border-radius: 6px; box-shadow: 0 8px 22px rgb(0 0 0 / 15%); }
  .menu button { display: block; width: 100%; padding: 7px 9px; border: 0; border-radius: 6px; background: transparent; text-align: left; font-size: 12px; }
  .menu button:hover { background: var(--hover); }
  .file-input { display: none; }
  .plugin-search { display: flex; align-items: center; gap: 7px; max-width: 260px; margin-bottom: 12px; padding: 0 9px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); color: var(--fg-muted); }
  .plugin-search input { width: 100%; min-width: 0; min-height: 29px; border: 0; background: transparent; color: var(--fg); font: inherit; outline: none; }
  .plugin-search:focus-within { outline: 2px solid var(--accent); outline-offset: 2px; }
  .plugin-cards { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 10px; }
  .plugin-card { display: flex; flex-direction: column; gap: 7px; padding: 13px 14px; border: 1px solid var(--line); border-radius: 8px; text-align: left; background: var(--surface); color: var(--fg-muted); font-size: 12px; overflow-wrap: anywhere; }
  .plugin-card:hover { background: var(--bg); border-color: var(--accent); }
  .plugin-card-title, .plugin-card-footer { display: flex; align-items: center; justify-content: space-between; flex-wrap: wrap; gap: 6px; width: 100%; }
  .plugin-card-title strong { color: var(--fg); font-size: 13px; }
  .plugin-card-footer { margin-top: auto; }
  .destinations { display: flex; flex-wrap: wrap; gap: 10px; margin-bottom: 16px; }
  .plugin-info { margin-top: 18px; padding-block: 12px; border-top: 1px solid var(--line); color: var(--fg-muted); }
  summary { cursor: pointer; }
  dl { display: grid; grid-template-columns: 70px minmax(0, 1fr); gap: 6px; font-size: 12px; }
  dd { margin: 0; overflow-wrap: anywhere; }
  .installer, .development, .confirmation { margin-bottom: 16px; padding: 14px; border: 1px solid var(--line); border-radius: 8px; }
  .installer p, .development p, .confirmation p { color: var(--fg-muted); }
  .confirmation button { margin-right: 6px; }
  .trust { display: flex; gap: 8px; align-items: center; margin: 12px 0; }
  .selected { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 10px; overflow-wrap: anywhere; }
  .development input[type=text] { display: block; width: 100%; padding: 7px 9px; margin-top: 6px; border: 1px solid var(--rim); border-radius: 6px; color: var(--fg); background: var(--bg); user-select: text; }
  .feedback { margin-bottom: 10px; }
  .feedback p { margin: 0 0 6px; }
  .error, .danger-button { color: var(--danger); overflow-wrap: anywhere; }
  .empty { color: var(--fg-muted); }
  @container settings-pane (min-width: 840px) { .plugin-cards { grid-template-columns: repeat(3, minmax(0, 1fr)); } }
  @container settings-pane (max-width: 470px) { .plugin-cards { grid-template-columns: minmax(0, 1fr); } }
</style>
