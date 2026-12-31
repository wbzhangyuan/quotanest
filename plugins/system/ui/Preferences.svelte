<script lang="ts">
  import { untrack, onMount } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import SettingsFrame from "../../../packages/plugin-ui/src/SettingsFrame.svelte";
  import { popoverItems } from "../../../packages/plugin-ui/src/lib/popover-display";
  let { context }: { context: PluginContext } = $props();
  const client = createHostClient(untrack(() => context));
  import ChoicePicker from "../../../packages/plugin-ui/src/ChoicePicker.svelte";
  import { systemItems } from "../../../packages/plugin-ui/src/lib/settings-catalog";
</script>
<SettingsFrame {context}>
 {#snippet children(settings,saving,save)}
  {@const disabled = saving || !settings.menuBarSupported}
  <section aria-label="系统指标显示内容">          <div class="display-table popover-table system-table" role="table" aria-label="系统指标显示内容" aria-describedby="system-help" aria-busy={saving}>
            <div class="table-row table-head" role="row"><span role="columnheader">系统指标</span><span role="columnheader">数据长度</span><span role="columnheader">显示</span></div>
            {#each systemItems as item}
              <div class="table-row" role="row" data-setting={`system-${item.key}`}>
                <div class="item-label" role="rowheader"><span id={`system-${item.key}`}>{item.label}</span><small>{item.help}</small></div>
                <div role="cell" data-setting={`network-length-${item.key}`}>
                  {#if item.key === "upload" || item.key === "download"}
                    {@const direction = item.key}
                    <ChoicePicker compact id={`network-length-${direction}`} label={`${item.label}数据长度`}
                      value={String(settings.preferences.menuBarNetworkLengths?.[direction] ?? 3)}
                      options={[3, 4, 5, 6, 7, 8].map(length => ({ value: String(length), label: `${length} 字符` }))}
                      {disabled} onchange={value => { void save(() => client.setMenuBarNetworkLength(direction, Number(value))); }} />
                  {/if}
                </div>
                <div class="toggle-cell" role="cell">
                  <button class="switch" type="button" role="switch" disabled={disabled} aria-checked={settings.preferences.menuBarSystemItems[item.key]}
                    aria-labelledby={`system-${item.key}`} onclick={() => void save(() => client.setMenuBarSystemItems({ ...settings.preferences.menuBarSystemItems, [item.key]: !settings.preferences.menuBarSystemItems[item.key] }))}><span></span></button>
                </div>
              </div>
            {/each}
          </div>
          <p class="note" id="system-help">每 2 秒更新已开启的指标，获取不到时显示「—」。<br />CPU、GPU、RAM、DISK 显示使用率；上传与下载分别以红点、蓝点标记。<br />数据长度包含数字和小数点，不含单位，例如 12.34 为 5 个字符。修改后菜单栏右侧自动调整宽度。</p>
</section>
 {/snippet}
</SettingsFrame>
<style>
 p { font-size: 14px; line-height: 1.65; color: var(--fg-dim); }
  .table-row { display: grid; grid-template-columns: minmax(0, 1fr) 164px 58px; align-items: center; gap: 24px; min-height: 57px; border-bottom: 1px solid var(--line); }
  .table-head { min-height: 40px; border-top: 1px solid var(--line); color: var(--fg-dim); font-size: 13px; }
  .table-head span:last-child { text-align: right; padding-right: 8px; }
  .table-head span:nth-child(2) { padding-left: 12px; }
  .item-label { display: flex; align-items: baseline; flex-wrap: wrap; gap: 8px; font-size: 16px; padding: 10px 0; }
  small { font-size: 13px; color: var(--fg-dim); }
  .toggle-cell { display: flex; justify-content: flex-end; }
  .note { margin-top: 17px; }
  .popover-table { margin-top: 20px; }
  .popover-table :global(.table-row) { grid-template-columns: minmax(0, 1fr) 58px; }
  .system-table :global(.table-row) { grid-template-columns: minmax(0, 1fr) 100px 42px; gap: 14px; }
  .switch { flex: 0 0 42px; width: 42px; height: 25px; border: 1px solid var(--rim); padding: 2px; border-radius: 20px; background: var(--track); }
  .switch span { display: block; width: 19px; height: 19px; border-radius: 50%; background: var(--fg-muted); transition: transform 120ms ease; }
  .switch[aria-checked="true"] { background: var(--accent-button); border-color: var(--accent-button); }
  .switch[aria-checked="true"] span { transform: translateX(16px); background: var(--accent-on-button); }
  button:focus-visible { outline: 2px solid var(--accent); outline-offset: 3px; }
  button:disabled { cursor: default; opacity: 0.5; }

  @media (prefers-reduced-motion: reduce) { .switch span { transition: none; } }
</style>
