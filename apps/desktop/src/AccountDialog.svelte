<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./Icon.svelte";

  let { onclose, intent = "login" }: { onclose: () => void; intent?: "login" | "switch" } = $props();
  let dialog: HTMLDialogElement;
  let emailInput: HTMLInputElement;
  let register = $state(false);
  let email = $state("");
  let verificationCode = $state("");
  let password = $state("");
  let confirmation = $state("");
  let showPassword = $state(false);
  let error = $state("");
  let unavailable = $state(false);
  let verificationUnavailable = $state(false);

  onMount(() => {
    dialog.showModal();
    emailInput.focus();
  });

  function close(): void {
    // 主动关闭原生对话框，让浏览器恢复打开前的焦点；父组件卸载时清空输入。
    dialog.close();
  }

  function keepFocus(event: KeyboardEvent): void {
    if (event.key !== "Tab") return;
    const controls = dialog.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled)");
    const first = controls[0];
    const last = controls[controls.length - 1];
    // 在表单首尾循环，避免 WebView / 浏览器把焦点移出账号对话框。
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  function switchMode(): void {
    register = !register;
    verificationCode = "";
    password = "";
    confirmation = "";
    showPassword = false;
    error = "";
    unavailable = false;
    verificationUnavailable = false;
    emailInput.focus();
  }

  function requestVerificationCode(): void {
    if (!emailInput.reportValidity()) return;
    error = "";
    unavailable = false;
    verificationUnavailable = true;
  }

  function submit(event: SubmitEvent): void {
    event.preventDefault();
    error = "";
    unavailable = false;
    if (register && password !== confirmation) {
      error = "两次输入的密码不一致";
      return;
    }
    // 此阶段只有界面，没有认证接口；不保存凭证，也不生成登录成功状态。
    unavailable = true;
  }
</script>

<dialog bind:this={dialog} aria-labelledby="account-title" onclose={onclose} onkeydown={keepFocus}>
  <button class="close" type="button" aria-label="关闭账号窗口" onclick={close}><Icon name="close" size={18} /></button>
  <div class="avatar" aria-hidden="true"><Icon name="user" size={24} /></div>
  <h2 id="account-title">{register ? "创建 QuotaNest 账号" : intent === "switch" ? "切换 QuotaNest 账号" : "登录 QuotaNest"}</h2>
  <p class="subtitle">{register ? "使用邮箱创建你的账号" : intent === "switch" ? "使用其他邮箱账号登录" : "使用邮箱和密码登录"}</p>

  <form onsubmit={submit}>
    <label for="account-email">邮箱</label>
    <input bind:this={emailInput} id="account-email" type="email" name="email" bind:value={email} placeholder="请输入邮箱地址" autocomplete="username" autocapitalize="none" spellcheck="false" required oninput={() => { verificationCode = ""; verificationUnavailable = false; error = ""; unavailable = false; }} />

    {#if register}
      <label for="account-verification-code">邮箱验证码</label>
      <div class="verification-field">
        <input id="account-verification-code" type="text" name="verificationCode" bind:value={verificationCode} placeholder="请输入邮箱验证码" autocomplete="one-time-code" required oninput={() => { error = ""; unavailable = false; }} />
        <button type="button" onclick={requestVerificationCode}>获取验证码</button>
      </div>
      {#if verificationUnavailable}<p class="feedback" role="status">邮箱验证码服务暂未开放，当前无法发送。</p>{/if}
    {/if}

    <label for="account-password">密码</label>
    <div class="password-field">
      <input id="account-password" type={showPassword ? "text" : "password"} name="password" bind:value={password} placeholder={register ? "请设置密码" : "请输入密码"} autocomplete={register ? "new-password" : "current-password"} required oninput={() => { error = ""; unavailable = false; }} />
      <button class="visibility" type="button" aria-label={showPassword ? "隐藏密码" : "显示密码"} aria-pressed={showPassword} onclick={() => showPassword = !showPassword}><Icon name={showPassword ? "eyeOff" : "eye"} size={18} /></button>
    </div>

    {#if register}
      <label for="account-confirmation">确认密码</label>
      <input id="account-confirmation" type={showPassword ? "text" : "password"} name="confirmation" bind:value={confirmation} placeholder="请再次输入密码" autocomplete="new-password" required aria-invalid={error ? true : undefined} aria-describedby={error ? "account-error" : undefined} oninput={() => { error = ""; unavailable = false; }} />
    {/if}

    {#if error}<p class="error" id="account-error" role="alert">{error}</p>{/if}
    {#if unavailable}<p class="feedback" role="status">{register ? "注册暂未开放，请稍后再试。" : "登录暂未开放，请稍后再试。"}</p>{/if}
    <button class="primary" type="submit">{register ? "注册" : "登录"}</button>
  </form>

  <p class="switch">{register ? "已有账号？" : "还没有账号？"}<button type="button" onclick={switchMode}>{register ? "返回登录" : "新用户注册"}</button></p>
</dialog>

<style>
  dialog { box-sizing: border-box; width: calc(100% - 32px); max-width: 360px; max-height: calc(100% - 24px); margin: auto; padding: 24px; border: 1px solid var(--rim); border-radius: 16px; background: var(--bg); color: var(--fg); box-shadow: 0 12px 40px rgb(0 0 0 / 20%); overflow-y: auto; }
  dialog::backdrop { background: rgb(0 0 0 / 32%); }
  :global(:root[data-window="popover"]) dialog::backdrop { border-radius: 16px; }
  button { border: 0; }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .close { position: absolute; top: 10px; right: 10px; display: grid; place-items: center; width: 30px; height: 30px; padding: 0; border-radius: 50%; background: transparent; color: var(--fg-dim); }
  .close:hover { background: var(--hover); }
  .avatar { display: grid; place-items: center; width: 48px; height: 48px; margin: 0 auto 12px; border-radius: 50%; color: var(--accent); background: var(--dot-ring); }
  h2 { margin: 0; text-align: center; font-size: 20px; font-weight: 700; letter-spacing: -0.4px; }
  .subtitle { margin: 6px 0 20px; text-align: center; color: var(--fg-dim); font-size: 12px; }
  form { display: flex; flex-direction: column; gap: 7px; }
  label { font-size: 12px; font-weight: 600; }
  label:not(:first-child) { margin-top: 7px; }
  input { box-sizing: border-box; width: 100%; min-width: 0; height: 40px; padding: 0 11px; border: 1px solid var(--line); border-radius: 8px; background: var(--action-bg); color: var(--fg); font: inherit; font-size: 13px; user-select: text; -webkit-user-select: text; }
  input::placeholder { color: var(--fg-dim); }
  input:focus { outline: 2px solid var(--accent); outline-offset: -1px; }
  input[aria-invalid="true"] { border-color: var(--danger); }
  .verification-field { display: flex; gap: 8px; }
  .verification-field input { flex: 1; }
  .verification-field button { flex: none; height: 40px; padding: 0 10px; border: 1px solid var(--rim); border-radius: 8px; background: var(--bg); color: var(--accent); font: inherit; font-size: 12px; white-space: nowrap; }
  .verification-field button:hover { background: var(--hover); }
  .password-field { position: relative; }
  .password-field input { padding-right: 44px; }
  .visibility { position: absolute; right: 4px; top: 4px; display: grid; place-items: center; width: 32px; height: 32px; padding: 0; border-radius: 5px; background: transparent; color: var(--fg-muted); }
  .visibility:hover { background: var(--hover); }
  .primary { height: 40px; margin-top: 10px; border-radius: 8px; background: var(--accent-button); color: var(--accent-on-button); font-weight: 600; }
  .primary:hover { filter: brightness(1.08); }
  .primary:active { filter: brightness(0.95); }
  .switch { display: flex; align-items: center; justify-content: center; flex-wrap: wrap; gap: 4px; margin: 16px 0 0; color: var(--fg-dim); font-size: 12px; }
  .switch button { padding: 4px; border-radius: 4px; background: transparent; color: var(--accent); font-weight: 600; }
  .switch button:hover { background: var(--hover); }
  .error, .feedback { margin: 5px 0 0; font-size: 12px; overflow-wrap: anywhere; }
  .error { color: var(--danger); }
  .feedback { color: var(--fg-muted); }
  @media (max-width: 320px) { .verification-field { flex-direction: column; } .verification-field button { width: 100%; } }
</style>
