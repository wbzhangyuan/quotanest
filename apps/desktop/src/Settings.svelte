<script lang="ts">
  import PluginSettings from "./PluginSettings.svelte";
  import { onMount, tick } from "svelte";
  import { desktopSettings, setApplicationBehavior, setMenuBarSummary, setMenuBarItemSpacing, setPopoverItems, setTimeZone, onDesktopSettings, onSettingsNavigate, pendingSettingsPage } from "./ipc";
  import { popoverItems } from "./lib/popover-display";
  import TimeZonePicker from "./TimeZonePicker.svelte";
  import type { DesktopSettings } from "$protocol/DesktopSettings";
  import type { PopoverItems } from "$protocol/PopoverItems";
  import Icon from "./Icon.svelte";
  import AccountSettings from "./AccountSettings.svelte";
  import EnvironmentSettings from "./EnvironmentSettings.svelte";
  import AboutSettings from "./AboutSettings.svelte";
  import ApplicationBehaviorSettings from "./ApplicationBehaviorSettings.svelte";
  import SettingsSearch from "./SettingsSearch.svelte";
  import { type SettingEntry } from "./lib/settings-catalog";
  import SettingsPanels from "./SettingsPanels.svelte";
  import MenuPreview from "./MenuPreview.svelte";
  import NotificationSettings from "./NotificationSettings.svelte";
  import logo from "./assets/logo.png";
  import { version as appVersion } from "../src-tauri/tauri.conf.json";
  import { pluginSettingsOrder, settingsNavigation, isMac, type NavigationItem } from "./lib/settings-plugins";
  import { settingsSidebarLimit, sidebarMinWidth, sidebarWideLimit } from "./lib/settings-sidebar";
  import "./settings.css";

  import { createPluginFeed } from "./lib/plugins";
  const pluginFeed = createPluginFeed();
  const plugins = $derived([...$pluginFeed.plugins].sort((a, b) => pluginSettingsOrder(a) - pluginSettingsOrder(b)));
  const navigation = $derived(settingsNavigation(plugins));
  const pages = $derived(navigation.pages);
  const groups = ["基础设置", "功能设置", "扩展与维护"];
  let page = $state("general");
  let selectedPluginId = $state("");
  const selectedPlugin = $derived(plugins.find(plugin => plugin.manifest.id === selectedPluginId));
  const sidebarStorageKey = "quotanest.settings.sidebar";
  const collapsedWidth = 56;
  let sidebarCollapsed = $state(false);
  let sidebarWidth = $state(224);
  let compactSidebarWidth = $state<number>();
  let shell: HTMLDivElement;
  let shellWidth = $state(0);
  let layoutLoaded = $state(false);
  let drag = $state<{ pointerId: number; x: number; width: number } | null>(null);
  const sidebarMaxWidth = $derived(settingsSidebarLimit(shellWidth));
  const compactSidebar = $derived(sidebarMaxWidth < sidebarWideLimit);
  const expandedSidebarWidth = $derived(Math.min(compactSidebar ? compactSidebarWidth ?? sidebarWidth : sidebarWidth, sidebarMaxWidth));
  const visibleSidebarWidth = $derived(sidebarCollapsed ? collapsedWidth : expandedSidebarWidth);
  function resizeSidebar(width: number) {
    sidebarCollapsed = false;
    const next = Math.round(Math.max(sidebarMinWidth, Math.min(sidebarMaxWidth, width)));
    // 窄窗的临时调整不能覆盖用户保存的宽窗偏好。
    if (compactSidebar) compactSidebarWidth = next;
    else {
      sidebarWidth = next;
      compactSidebarWidth = undefined;
    }
  }
  function startResize(event: PointerEvent) {
    if (event.button !== 0 || !event.isPrimary) return;
    const handle = event.currentTarget as HTMLDivElement;
    handle.setPointerCapture(event.pointerId);
    handle.focus();
    drag = { pointerId: event.pointerId, x: event.clientX, width: visibleSidebarWidth };
    event.preventDefault();
  }
  function moveResize(event: PointerEvent) {
    if (drag?.pointerId === event.pointerId && event.clientX !== drag.x) {
      if (drag.width === collapsedWidth && event.clientX < drag.x) return;
      resizeSidebar(drag.width + event.clientX - drag.x);
    }
  }
  function endResize(event: PointerEvent) {
    if (drag?.pointerId !== event.pointerId) return;
    drag = null;
    const handle = event.currentTarget as HTMLDivElement;
    if (handle.hasPointerCapture(event.pointerId)) handle.releasePointerCapture(event.pointerId);
  }
  function resizeWithKeyboard(event: KeyboardEvent) {
    const widths: Record<string, number> = {
      ArrowLeft: visibleSidebarWidth - 10,
      ArrowRight: sidebarCollapsed ? expandedSidebarWidth : visibleSidebarWidth + 10,
      Home: sidebarMinWidth,
      End: sidebarMaxWidth,
    };
    if (!(event.key in widths)) return;
    event.preventDefault();
    if (sidebarCollapsed && event.key === "ArrowLeft") return;
    resizeSidebar(widths[event.key]);
  }
  $effect(() => {
    if (!layoutLoaded || drag) return;
    try { localStorage.setItem(sidebarStorageKey, JSON.stringify({ collapsed: sidebarCollapsed, width: sidebarWidth })); }
    catch { /* 存储不可用时，布局仍可在当前窗口使用。 */ }
  });
  onMount(() => {
    try {
      const layout = JSON.parse(localStorage.getItem(sidebarStorageKey) ?? "null");
      if (typeof layout?.collapsed === "boolean") sidebarCollapsed = layout.collapsed;
      if (typeof layout?.width === "number" && Number.isFinite(layout.width)) {
        sidebarWidth = Math.round(Math.max(sidebarMinWidth, Math.min(sidebarWideLimit, layout.width)));
      }
    } catch { /* 无法读取布局时使用默认值。 */ }
    layoutLoaded = true;
    shellWidth = shell.clientWidth;
    const observer = new ResizeObserver(() => { shellWidth = shell.clientWidth; });
    observer.observe(shell);
    return () => observer.disconnect();
  });
  const usagePage = $derived(pages.find(item => item.id === "feature:usage" && !item.plugin?.error));
  const current = $derived(pages.find(item => item.id === page) ?? pages[0]);
  let settings = $state<DesktopSettings | null>(null);
  let loading = $state(true);
  let saving = $state(false);
  let error = $state("");
  let saved = $state(false);
  let saveFailed = $state(false);
  let pendingSaves = $state(0);
  let saveVersion = 0;
  async function trackSave<T>(command: () => Promise<T>): Promise<T> {
    const version = ++saveVersion;
    pendingSaves++;
    saved = false;
    saveFailed = false;
    try {
      const value = await command();
      if (version === saveVersion) saved = true;
      return value;
    } catch (cause) {
      if (version === saveVersion) saveFailed = true;
      throw cause;
    } finally {
      pendingSaves--;
    }
  }
  let requestedTarget = $state<SettingEntry | null>(null);
  let locateVersion = 0;
  let located: HTMLElement | null = null;
  let highlightTimer: ReturnType<typeof setTimeout>;
  let cancelTargetWait: (() => void) | undefined;
  function clearHighlight() {
    clearTimeout(highlightTimer);
    located?.classList.remove("setting-located");
    located = null;
  }
  async function locate(entry: SettingEntry) {
    const version = ++locateVersion;
    await tick();
    if (version !== locateVersion || page !== entry.page) return;
    if (!shell.querySelector(entry.target)) {
      await new Promise<void>(resolve => {
        const observer = new MutationObserver(() => {
          if (version !== locateVersion || shell.querySelector(entry.target)) finish();
        });
        const timeout = setTimeout(finish, 3000);
        function finish() {
          observer.disconnect();
          clearTimeout(timeout);
          cancelTargetWait = undefined;
          resolve();
        }
        cancelTargetWait = finish;
        observer.observe(shell, { childList: true, subtree: true });
      });
    }
    if (version !== locateVersion || page !== entry.page) return;
    const selector = shell.querySelector(entry.target) ? entry.target : entry.fallback ?? "main header";
    clearHighlight();
    const target = shell.querySelector<HTMLElement>(selector) ?? shell.querySelector<HTMLElement>("main header");
    if (!target) return;
    // 展开目标控件所在的说明分组，再测量位置并送入焦点。
    for (let parent: HTMLElement | null = target; parent; parent = parent.parentElement) {
      if (parent instanceof HTMLDetailsElement) parent.open = true;
    }
    await tick();
    if (version !== locateVersion || page !== entry.page) return;
    target.scrollIntoView({ block: "center", behavior: "instant" });
    const focusable = 'button:not(:disabled):not([aria-disabled="true"]), input:not(:disabled):not([type="file"]), a[href]';
    const control = target.matches(focusable) ? target
      : target.querySelector<HTMLElement>("h1[tabindex]") ?? target.querySelector<HTMLElement>(focusable);
    if (control) control.focus({ preventScroll: true });
    else { target.tabIndex = -1; target.focus({ preventScroll: true }); }
    target.classList.add("setting-located");
    located = target;
    highlightTimer = setTimeout(clearHighlight, 2200);
  }
  function openPage(nextPage: string, pluginId = "") {
    locateVersion++;
    cancelTargetWait?.();
    clearHighlight();
    requestedTarget = null;
    page = nextPage;
    selectedPluginId = page === "plugins" ? pluginId : "";
    shell.querySelector("main")?.scrollTo({ top: 0 });
  }
  function openPanel(destination: string, pluginId: string) {
    jumpToSetting({ id: destination, page: destination, pluginId, label: "", category: "", keywords: "",
      target: `[data-plugin-settings="${pluginId}"]` });
  }
  function navigateItem(item: NavigationItem) {
    if (item.plugin?.error) openPage("plugins", item.plugin.manifest.id);
    else if (item.shortcut && item.plugin) openPanel(item.shortcut, item.plugin.manifest.id);
    else openPage(item.id);
  }
  $effect(() => {
    if ($pluginFeed.loading || $pluginFeed.error) return;
    if ((page !== "account" && !pages.some(item => item.id === page)) ||
        (page === "plugins" && selectedPluginId && !selectedPlugin)) openPage("plugins");
  });
  function jumpToSetting(entry: SettingEntry) {
    openPage(entry.page, entry.pluginId);
    requestedTarget = entry;
  }
  $effect(() => {
    if (requestedTarget && (!loading || page === "environment" || page === "account" || page === "about" || page === "plugins")) {
      const entry = requestedTarget;
      requestedTarget = null;
      void locate(entry);
    }
  });
  onMount(() => () => { locateVersion++; cancelTargetWait?.(); clearHighlight(); });
  let spacingDraft = $state(12);
  let spacingSaving = $state(false);
  let pendingSpacing: number | null = null;
  $effect(() => {
    if (!spacingSaving) spacingDraft = settings?.preferences.menuBarItemSpacing ?? 12;
  });
  const disabled = $derived(saving || !settings?.menuBarSupported);
  let settingsVersion = 0;
  async function save(command: () => Promise<DesktopSettings>) {
    if (!settings || saving) return;
    saving = true;
    error = "";
    try { settings = await trackSave(command); }
    catch (cause) { error = String(cause); }
    finally { saving = false; }
  }
  async function changeSpacing(spacing: number) {
    if (!settings || (saving && !spacingSaving)) return;
    spacingDraft = spacing;
    pendingSpacing = spacing;
    if (spacingSaving) return;
    spacingSaving = true;
    // 写入串行执行；拖动期间只保留下一次的最新值，不丢失松手时的选择。
    await save(async () => {
      let next = settings!;
      while (pendingSpacing !== null) {
        const value = pendingSpacing;
        pendingSpacing = null;
        if (next.preferences.menuBarItemSpacing === value) continue;
        next = await setMenuBarItemSpacing(value);
        settings = next;
      }
      return next;
    });
    pendingSpacing = null;
    spacingSaving = false;
  }
  async function load() {
    loading = true;
    error = "";
    const version = ++settingsVersion;
    try { const next = await desktopSettings(); if (version === settingsVersion) settings = next; }
    catch (cause) { error = String(cause); }
    finally { loading = false; }
  }
  onMount(() => {
    let disposed = false;
    let off: (() => void) | undefined;
    let offNavigation: (() => void) | undefined;
    let navigationVersion = 0;
    function navigate(value: string | null) {
      if (!disposed && value && (/^[a-zA-Z0-9_-]+$/).test(value)) {
        const mapped = value === "alerts" || value === "display" ? "notifications" : value;
        openPage(mapped === "account" || pages.some(item => item.id === mapped) ? mapped : "general");
      }
    }
    void (async () => {
      try {
        const unsubscribe = await onSettingsNavigate(value => { navigationVersion++; navigate(value); });
        if (disposed) { unsubscribe(); return; }
        offNavigation = unsubscribe;
        const version = navigationVersion;
        const pending = await pendingSettingsPage();
        if (version === navigationVersion) navigate(pending);
      } catch (cause) { if (!disposed) error = `读取设置入口失败：${String(cause)}`; }
    })();
    void (async () => {
      try {
        const unsubscribe = await onDesktopSettings(next => { if (!disposed) { settingsVersion++; settings = next; } });
        if (disposed) { unsubscribe(); return; }
        off = unsubscribe;
      } catch (cause) { error = `订阅设置失败：${String(cause)}`; }
      if (!disposed) await load();
    })();
    return () => { disposed = true; off?.(); offNavigation?.(); };
  });
  function toggle() {
    if (settings) void save(() => setMenuBarSummary(!settings!.preferences.menuBarSummary));
  }
  function togglePopover(item: keyof PopoverItems) {
    if (!settings) return;
    const usagePage = $derived(pages.find(item => item.id === "feature:usage" && !item.plugin?.error));
  const current = popoverItems(settings.preferences);
    void save(() => setPopoverItems({ ...current, [item]: !current[item] }));
  }

</script>

<div class="settings-shell" class:resizing={drag !== null} bind:this={shell} style:--rail-width={visibleSidebarWidth + "px"}>
  <div class="settings-topbar">
    <div class="breadcrumb-group">
      <button class="sidebar-toggle" type="button" aria-label={sidebarCollapsed ? "展开侧栏" : "收缩侧栏"}
        title={sidebarCollapsed ? "展开侧栏" : "收缩侧栏"} aria-expanded={!sidebarCollapsed} aria-controls="settings-navigation"
        onclick={() => { sidebarCollapsed = !sidebarCollapsed; }}>
        <span class:point-left={!sidebarCollapsed}><Icon name="chevron" size={16} /></span>
      </button>
      <div class="breadcrumb" aria-label="当前位置">
        {current.group}　›　{#if page === "account"}<strong>账号管理</strong>
        {:else if page === "plugins" && selectedPlugin}插件管理 / <strong>{selectedPlugin.manifest.name}</strong>
        {:else}<strong>{current.label}</strong>{/if}
      </div>
    </div>
    <SettingsSearch onselect={jumpToSetting} {plugins} />
    <div class="save-status" role="status" class:saved={saved && !pendingSaves}>
      {#if pendingSaves}正在保存…{:else if saveFailed}保存失败{:else if !error && !settings?.preferencesError && (saved || settings)}<span>✓　已保存</span>{/if}
    </div>
  </div>

  <aside class:collapsed={sidebarCollapsed}>
    <nav id="settings-navigation" aria-label="设置分类">
      {#each groups as group}
        {@const items = pages.filter(item => item.group === group)}
        {#if items.length}
          <div class="rail-group" role="group" aria-label={group}>
            {#if !sidebarCollapsed}<h2>{group}</h2>{/if}
            {#each items as item (item.id)}
              {@const active = page === item.id || (page === "account" && item.id === "general")}
              <button class="rail-item" class:selected={active} aria-label={item.label + (item.plugin?.error ? "，启动失败" : "")}
                title={item.label} aria-current={active ? "page" : undefined} onclick={() => navigateItem(item)}>
                <Icon name={item.icon} size={16}/>{#if !sidebarCollapsed}<span>{item.label}</span>{/if}
                {#if item.plugin?.error}<small class="error">!</small>{/if}
              </button>
            {/each}
          </div>
        {/if}
      {/each}
    </nav>
    <div class="brand"><img src={logo} alt="" width="27" height="27" />{#if !sidebarCollapsed}<b>QuotaNest</b><small>v{appVersion}</small>{/if}</div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions (分隔线可用键盘调整。) -->
    <div class="sidebar-resizer" role="separator" tabindex="0" aria-label="调整设置侧栏宽度"
      aria-orientation="vertical" aria-controls="settings-navigation" aria-valuemin={sidebarCollapsed ? collapsedWidth : sidebarMinWidth}
      aria-valuemax={sidebarMaxWidth} aria-valuenow={visibleSidebarWidth}
      onpointerdown={startResize} onpointermove={moveResize} onpointerup={endResize}
      ondblclick={() => resizeSidebar(224)} onpointercancel={endResize} onlostpointercapture={endResize} onkeydown={resizeWithKeyboard}></div>
  </aside>

  <main aria-busy={(page === "general" || page === "menu") && loading}>
    {#if page === "account"}<AccountSettings />
    {:else if page === "environment"}
      {#key $pluginFeed.plugins}
        <EnvironmentSettings onopen={openPage} usagePage={usagePage?.id} />
      {/key}
    {:else if page === "about" || page === "plugins"}
      {#if page === "about"}
        <header class="settings-page-heading"><div><h1>{current.label}</h1><p>{current.description}</p></div></header>
        <AboutSettings />
      {:else}
        <PluginSettings feed={pluginFeed} {plugins} selected={selectedPlugin} onopen={openPanel}
          onselect={id => openPage("plugins", id)} />
      {/if}
    {:else}
      <header class="settings-page-heading"><div><h1>{current.label}</h1><p>{current.description}</p></div>
        {#if current.plugin}
          <div class="feature-actions">
            {#if usagePage && current.id === usagePage.id}
              <button class="settings-button" onclick={() => openPage("environment")}>环境检测</button>
            {/if}
            <button class="settings-button" onclick={() => openPage("plugins", current.plugin?.manifest.id)}>管理插件</button>
          </div>
        {/if}
      </header>
      {#if loading}<p class="settings-note" role="status">正在读取设置…</p>
      {:else if settings}
        {#if settings.preferencesError}<p class="error" role="alert">{settings.preferencesError}</p>{/if}
        {#if page === "menu"}
          {#if settings.menuBarSupported}
            <MenuPreview {settings} panels={navigation.panels} spacing={spacingDraft} {save} {saving} />
          {/if}
          <div class="global-controls">
            {#if isMac}
              <div data-setting="notch-showMenuBarIcon">
                <span>显示菜单栏图标</span>
                <button class="switch" type="button" role="switch" aria-label="显示菜单栏图标"
                  aria-checked={settings.preferences.notch.showMenuBarIcon} disabled={disabled}
                  onclick={() => save(() => setApplicationBehavior("showMenuBarIcon", !settings!.preferences.notch.showMenuBarIcon))}><span></span></button>
              </div>
            {/if}
            <div class="summary-row" data-setting="summary">
              <span id="summary-label">显示常驻摘要</span>
              <button class="switch" type="button" role="switch" aria-checked={settings.preferences.menuBarSummary}
                aria-labelledby="summary-label" disabled={disabled} onclick={toggle}><span></span></button>
            </div>
            <div class="spacing-section" data-setting="spacing">
              <label for="item-spacing">项目间距</label>
              <div class="spacing-control"><input id="item-spacing" type="range" min="0" max="24" step="1" value={spacingDraft}
                disabled={!settings.menuBarSupported || (saving && !spacingSaving)}
                oninput={event => { void changeSpacing(event.currentTarget.valueAsNumber); }} /><output for="item-spacing">{spacingDraft} px</output></div>
            </div>
          </div>
          {#if !settings.menuBarSupported}<p class="settings-note">常驻摘要支持 macOS 与 Windows。</p>{/if}
          {#if settings.widgetBridgeError}<p class="error" role="alert">{settings.widgetBridgeError}</p>{/if}
        {:else if page === "general"}
          <ApplicationBehaviorSettings options={settings.preferences.notch} {saving} onsave={save} />
          <section class="settings-section time-section" aria-labelledby="time-title">
            <div class="settings-meta"><h2 id="time-title">软件时区设置</h2>
              <p id="time-help">决定时间展示、今日用量归日与日／周／月／年统计边界。</p></div>
            <div class="settings-controls">
              <TimeZonePicker value={settings.preferences.timeZone} {saving} onchange={value => { void save(() => setTimeZone(value)); }} />
              <p class="settings-note">选择后自动保存，地区时区会自动适应夏令时。</p>
            </div>
          </section>
          <section class="settings-section">
            <div class="settings-meta"><h2>QuotaNest 账号</h2><p>查看个人资料和登录状态。</p></div>
            <div><button class="settings-button" onclick={() => openPage("account")}>账号管理 <Icon name="chevron" size={13}/></button></div>
          </section>
        {:else if page === "notifications"}
          <NotificationSettings {settings} {saving} onsave={save} />
        {/if}
        {#if page !== "general"}
          {#if $pluginFeed.loading}<p role="status">正在读取插件…</p>
          {:else if current.plugin?.error}
            <p class="error" role="alert">{current.plugin.error}</p>
            <button class="settings-button" onclick={() => openPage("plugins", current.plugin?.manifest.id)}>前往插件管理</button>
          {:else}
            <SettingsPanels {page} panels={navigation.panels} {settings} {saving} onToggleDisplay={togglePopover}
              {trackSave} manage={id => openPage("plugins", id)} />
          {/if}
          {#if $pluginFeed.error}
            <p class="error">{$pluginFeed.error}</p>
            <button class="settings-button" onclick={() => pluginFeed.refresh()}>重新读取插件</button>
          {/if}
        {/if}
      {/if}
    {/if}
    {#if page !== "about" && page !== "environment" && error}
      <p class="error" role="alert">{error}</p>
      {#if !settings}<button class="settings-button" onclick={load} disabled={loading}>重新读取</button>{/if}
    {/if}
  </main>
</div>

<style>
  .settings-shell { display: grid; height: 100vh; grid-template: 56px minmax(0, 1fr) / var(--rail-width) minmax(0, 1fr); background: var(--surface); }
  .settings-topbar { grid-column: 1 / -1; position: relative; z-index: 3; display: grid; grid-template-columns: minmax(0, 1fr) minmax(210px, 310px) minmax(0, 1fr); align-items: center; gap: 12px; padding: 0 14px; background: var(--settings-rail); border-bottom: 1px solid var(--line); }
  .breadcrumb-group { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .breadcrumb { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--fg-muted); font-size: 12px; }
  .breadcrumb strong { color: var(--fg); font-weight: 600; }
  .sidebar-toggle { display: grid; place-items: center; flex: 0 0 28px; height: 28px; padding: 0; border: 0; border-radius: 6px; color: var(--fg-muted); background: transparent; }
  .sidebar-toggle:hover { background: var(--hover); color: var(--fg); }
  .sidebar-toggle span { display: flex; }
  .point-left { transform: rotate(180deg); }
  .save-status { display: flex; align-items: center; gap: 4px; justify-self: end; font-size: 12px; color: var(--fg-muted); }
  .save-status.saved { color: var(--settings-ok-fg); }
  aside { display: flex; flex-direction: column; min-height: 0; position: relative; min-width: 0; background: var(--settings-rail); border-right: 1px solid var(--line); }
  nav { display: flex; flex-direction: column; gap: 20px; flex: 1; overflow: auto; padding: 20px 12px; }
  nav button { min-width: 0; border: 0; border-radius: 6px; background: transparent; text-align: left; }
  nav button:hover { background: var(--hover); }
  .rail-group { display: grid; grid-template-columns: minmax(0,1fr); gap: 3px; }
  .rail-group h2 { margin: 3px 12px 6px; color: var(--fg-muted); font-size: 12px; font-weight: 600; }
  .rail-item { display: flex; align-items: center; gap: 12px; min-height: 35px; padding: 5px 12px; color: var(--fg); font-weight: 500; font-size: 14px; }
  .rail-item span { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .rail-item.selected { color: var(--accent); background: var(--settings-brand-soft); font-weight: 600; }
  .collapsed .rail-item { justify-content: center; padding-inline: 0; gap: 0; }
  .brand { display: flex; align-items: center; gap: 10px; padding: 14px 0; margin-inline: 17px; border-top: 1px solid var(--line); }
  .brand small { margin-left: auto; color: var(--fg-muted); }
  .collapsed .brand { margin: 0 auto; }
  .feature-actions { display: flex; gap: 8px; }
  .global-controls { display: flex; flex-wrap: wrap; align-items: center; margin-block: 20px; gap: 20px 32px; padding-bottom: 20px; border-bottom: 1px solid var(--line); }
  .global-controls > div { flex: 1 0 156px; display: flex; align-items: center; justify-content: space-between; gap: 14px; font-size: 13px; font-weight: 600; }
  .global-controls .spacing-section { flex: 1.5 0 256px; }
  .global-controls label { white-space: nowrap; }
  .sidebar-resizer { position: absolute; z-index: 1; inset: 0 0 0 auto; width: 7px; cursor: col-resize; touch-action: none; }
  .sidebar-resizer::after { content: ""; position: absolute; inset: 0 0 0 auto; width: 2px; }
  .sidebar-resizer:hover::after, .sidebar-resizer:focus-visible::after, .resizing .sidebar-resizer::after { background: var(--accent); }
  .sidebar-resizer:focus-visible { outline: none; }
  .resizing { cursor: col-resize; user-select: none; }
  main { container: settings-pane / inline-size; min-width: 0; min-height: 0; overflow: auto; padding: 20px 28px 26px; }
  .spacing-control { display: flex; align-items: center; gap: 8px; flex: 0 1 210px; min-width: 115px; }
  input[type=range] { width: 100%; min-width: 0; margin: 0; accent-color: var(--accent); }
  output { white-space: nowrap; color: var(--fg-muted); font-size: 12px; }
  .error { color: var(--danger); overflow-wrap: anywhere; }
  main > .settings-page-heading h1 { font-size: 22px; }
  main > .settings-page-heading { border: 0; margin-bottom: 8px; }
  @media (max-width: 849px) {
    main { padding-inline: 17px; }
    .settings-topbar { grid-template-columns: minmax(0, 1fr) minmax(210px, 245px) minmax(0, 1fr); }
  }
</style>
