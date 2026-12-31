<script lang="ts">
  import { onDestroy } from "svelte";
  import Icon from "./Icon.svelte";
  import AccountDialog from "./AccountDialog.svelte";

  let dialogIntent = $state<"login" | "switch" | null>(null);
  let opener: HTMLButtonElement | null = null;
  let fileInput: HTMLInputElement;
  let name = $state("");
  let avatar = $state<string | null>(null);
  const hasChanges = $derived(name.length > 0 || avatar !== null);
  let reading = $state(false);
  let error = $state("");
  let feedback = $state("");
  let disposed = false;

  function openLogin(event: MouseEvent, intent: "login" | "switch") {
    opener = event.currentTarget as HTMLButtonElement;
    dialogIntent = intent;
  }
  function clearDraft() {
    if (avatar) URL.revokeObjectURL(avatar);
    avatar = null;
    name = "";
    error = "";
    feedback = "";
    fileInput.value = "";
  }
  async function chooseAvatar(event: Event) {
    const input = event.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file || reading) return;
    error = "";
    feedback = "";
    if (!["image/png", "image/jpeg", "image/webp"].includes(file.type) || file.size > 5 * 1024 * 1024) {
      error = "请选择不超过 5 MB 的 PNG、JPG 或 WebP 图片。";
      return;
    }
    reading = true;
    const url = URL.createObjectURL(file);
    let retained = false;
    try {
      const image = new Image();
      image.src = url;
      await image.decode();
      if (disposed) return;
      if (avatar) URL.revokeObjectURL(avatar);
      avatar = url;
      retained = true;
    } catch {
      if (!disposed) error = "无法读取这张图片，请选择有效的图片文件。";
    } finally {
      if (!retained) URL.revokeObjectURL(url);
      if (!disposed) reading = false;
    }
  }
  function saveProfile(event: SubmitEvent) {
    event.preventDefault();
    if (!hasChanges || reading) return;
    error = "";
    feedback = "";
    if (name.length > 0 && !name.trim()) { error = "账号名称不能只包含空格。"; return; }
    // 无账号接口时只保留当前页面的预览，不能冒充服务端保存或登录成功。
    feedback = "账号资料服务暂未开放，头像和名称尚未保存。";
  }
  onDestroy(() => {
    disposed = true;
    if (avatar) URL.revokeObjectURL(avatar);
  });
</script>

<section class="account-settings" aria-label="账号管理">
  <header class="settings-page-heading" data-setting="login">
    <div><h1>账号管理</h1><p>管理登录账号、个人资料与第三方账号绑定。</p></div>
    <button class="settings-button primary" type="button" aria-haspopup="dialog" onclick={(event) => openLogin(event, "login")}>登录账号</button>
  </header>
  <section class="settings-section" aria-label="当前状态">
    <div class="settings-meta"><h2>当前状态</h2></div>
    <div class="settings-controls settings-table">
      <div class="settings-row"><span>QuotaNest 账号</span><span class="settings-badge">未登录</span></div>
    </div>
  </section>
  <form class="settings-section" data-setting="profile" onsubmit={saveProfile}>
    <div class="settings-meta"><h2>个人资料</h2><p>账号服务暂未开放。以下资料可在本页预览，接入服务后才能保存到账号。</p></div>
    <div class="settings-controls">
      <div class="settings-table">
    <div class="settings-row profile-row" data-setting="avatar">
      <span>账号头像</span>
      <div class="avatar-editor">
        <button class="avatar-preview" type="button" aria-label="编辑账号头像" aria-busy={reading} disabled={reading} onclick={() => fileInput.click()}>
          {#if avatar}<img src={avatar} alt="头像预览" />{:else}<Icon name="user" size={30} />{/if}
        </button>
        <p class="hint">PNG、JPG 或 WebP，最大 5 MB</p>
        <input bind:this={fileInput} class="file-input" type="file" accept="image/png,image/jpeg,image/webp" aria-label="选择头像图片" tabindex="-1" onchange={chooseAvatar} />
      </div>
    </div>
    <div class="settings-row profile-row" data-setting="name"><label for="account-display-name">账号名称</label><div class="name-editor"><input id="account-display-name" type="text" bind:value={name} maxlength="40" placeholder="请输入账号名称" autocomplete="off" aria-describedby="name-help" oninput={() => { error = ""; feedback = ""; }} /><p class="hint" id="name-help">最多 40 个字符</p></div></div>
    <div class="settings-row profile-row" data-setting="email"><span>登录邮箱</span><span class="hint">登录后显示</span></div>
      </div>
    <div class="profile-actions" data-setting="profile-actions"><button class="settings-button primary" type="submit" disabled={reading || !hasChanges}>保存资料</button><button class="settings-button" type="button" disabled={reading || !hasChanges} onclick={clearDraft}>取消修改</button></div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if feedback}<p class="feedback" role="status">{feedback}</p>{/if}
    </div>
  </form>

  <section class="settings-section bindings" aria-labelledby="binding-title">
    <div class="settings-meta"><h2 id="binding-title">第三方账号</h2><p>登录及华为绑定服务接入后显示真实绑定信息。</p></div>
    <div class="settings-controls settings-table"><div class="settings-row"><span>华为账号</span><span class="settings-badge">绑定信息暂不可用</span></div></div>
  </section>
  <section class="settings-section sessions" aria-label="登录操作">
    <div class="settings-meta"><h2>登录管理</h2><p>切换 QuotaNest 账号不会更改本机 Claude Code 或 Codex 登录。</p></div>
    <div class="settings-controls">
      <div class="session-actions"><button class="settings-button" type="button" aria-haspopup="dialog" disabled aria-describedby="session-help" onclick={(event) => openLogin(event, "switch")}>切换账号</button><button class="settings-button logout" type="button" disabled aria-describedby="session-help">退出登录</button></div>
      <p id="session-help" class="settings-note">当前没有已登录的 QuotaNest 账号。</p>
    </div>
  </section>
</section>

{#if dialogIntent}<AccountDialog intent={dialogIntent} onclose={() => { dialogIntent = null; opener?.focus(); }} />{/if}

<style>
  .profile-row { display: grid; grid-template-columns: 72px minmax(0, 1fr); }
  .avatar-editor, .name-editor { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .avatar-preview { display: grid; place-items: center; width: 46px; height: 46px; flex: none; border-radius: 50%; overflow: hidden; padding: 0; border: 1px solid var(--line); background: var(--dot-ring); color: var(--accent); }
  .avatar-preview img { width: 100%; height: 100%; object-fit: cover; }
  .file-input { display: none; }
  .name-editor input { width: min(100%, 245px); min-width: 0; min-height: 32px; padding: 5px 8px; border: 1px solid var(--rim); border-radius: 6px; background: var(--bg); color: var(--fg); font: inherit; user-select: text; }
  .profile-row .hint { margin: 0; color: var(--fg-muted); font-size: 12px; }
  .avatar-preview:hover { background: var(--hover); }
  .profile-actions, .session-actions { display: flex; gap: 7px; flex-wrap: wrap; }
  .profile-actions { margin-top: 10px; }
  .bindings .settings-table { align-self: start; }
  .logout { color: var(--danger); }
  .error, .feedback { margin-top: 12px; }
  .error { color: var(--danger); }
  @media (prefers-color-scheme: dark) {
    .account-settings .settings-button:disabled {
      opacity: 1;
      border-color: var(--rim);
      color: var(--fg-dim);
      background: var(--bg);
    }
  }
</style>
