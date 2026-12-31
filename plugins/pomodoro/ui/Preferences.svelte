<script lang="ts">
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  let { context }: { context: PluginContext } = $props();
</script>
<section aria-label={context.contribution.title}>
  <p>专注 25 分钟，休息 5 分钟。关闭弹窗或隐藏卡片后继续计时；停用插件时保存实际用时。</p>
  <p>暂停时间与离线时间不计入历史；重启应用后等待手动开始。卸载默认保留历史。</p>
</section>
<style>section { color: var(--fg); border: 1px solid var(--line); border-radius: 12px; padding: 18px; } p { color: var(--fg-dim); font-size: 13px; line-height: 1.7; }</style>
