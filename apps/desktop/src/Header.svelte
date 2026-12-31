<script lang="ts">
  // 弹窗单行紧凑头部：左侧图标 + QuotaNest + 版本胶囊，右侧设置与账号入口。
  import { version as appVersion } from "../src-tauri/tauri.conf.json";
  import logoUrl from "./assets/logo.png?url";
  import Icon from "./Icon.svelte";
  import AccountDialog from "./AccountDialog.svelte";

  let accountOpen = $state(false);
  let accountButton: HTMLButtonElement;

  let {
    busy = false, pending = null, onSettings,
  }: {
    busy?: boolean; pending?: string | null; onSettings?: () => void;
  } = $props();
</script>

<header>
  <div class="brand-group">
    <span class="logo" style={`--logo: url("${logoUrl}")`} aria-hidden="true"></span>
    <span class="brand">QuotaNest</span>
    <span class="version" aria-label="软件版本">v{appVersion}</span>
  </div>
  <div class="meta-group">
    {#if onSettings}<button class="settings" type="button" disabled={busy} aria-busy={pending === "设置"} aria-label={pending === "设置" ? "正在打开设置…" : "设置"} title="设置" onclick={onSettings}><span class:pending={pending === "设置"}><Icon name={pending === "设置" ? "refresh" : "settings"} size={16}/></span></button><span class="vdiv" aria-hidden="true"></span>{/if}
    <button bind:this={accountButton} class="avatar" type="button" aria-label="账号登录" title="账号登录" aria-haspopup="dialog" onclick={() => accountOpen = true}>
      <Icon name="user" size={15} />
    </button>
  </div>
</header>

{#if accountOpen}<AccountDialog onclose={() => { accountOpen = false; accountButton.focus(); }} />{/if}

<style>
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 14px;
    flex: none;
    background: var(--popover-card, var(--surface));
    border-bottom: 1px solid var(--popover-card-line, var(--line));
  }
  .brand-group {
    display: flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }
  .logo {
    width: 22px;
    height: 22px;
    flex: none;
    background: var(--accent);
    mask: var(--logo) center / contain no-repeat;
    -webkit-mask: var(--logo) center / contain no-repeat;
  }
  .brand {
    font-size: 15.5px;
    font-weight: 750;
    letter-spacing: -0.35px;
    white-space: nowrap;
  }
  .version {
    flex: none;
    padding: 2px 6px;
    border-radius: 5px;
    background: var(--popover-pill-neutral-bg, var(--action-bg));
    color: var(--popover-pill-neutral-fg, var(--fg-dim));
    font-size: 10.5px;
    font-weight: 550;
    line-height: 1.25;
    white-space: nowrap;
  }
  .meta-group {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }
  .settings {
    display: grid;
    place-items: center;
    width: 27px;
    height: 27px;
    flex: none;
    padding: 0;
    border: 0;
    border-radius: 7px;
    background: transparent;
    color: var(--fg-muted);
  }
  .settings:hover:not(:disabled) { background: var(--hover); color: var(--accent); }
  .settings:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .settings:disabled { opacity: .5; cursor: default; }
  .settings span { display: flex; }
  .vdiv {
    width: 1px;
    height: 14px;
    background: var(--popover-card-line, var(--line));
    flex: none;
  }
  .avatar {
    display: grid;
    place-items: center;
    width: 27px;
    height: 27px;
    flex: none;
    padding: 0;
    border: 1px solid var(--popover-card-line, var(--line));
    border-radius: 50%;
    background: var(--popover-inset, var(--action-bg));
    color: var(--fg-muted);
  }
  .avatar:hover { background: var(--hover); color: var(--accent); }
  .avatar:active { background: var(--active); }
  .avatar:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .pending { animation: spin .8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  @media (prefers-reduced-motion: reduce) { .pending { animation: none; } }
  @media (max-width: 380px) { .version { display: none; } }
</style>
