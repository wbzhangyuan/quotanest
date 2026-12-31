<script lang="ts">
  import { untrack, onMount } from "svelte";
  import type { PluginContext } from "../../../packages/plugin-sdk/src";
  import { createHostClient } from "../../../packages/plugin-sdk/src/host";
  import SettingsFrame from "../../../packages/plugin-ui/src/SettingsFrame.svelte";
  import { popoverItems } from "../../../packages/plugin-ui/src/lib/popover-display";
  let { context }: { context: PluginContext } = $props();
  const client = createHostClient(untrack(() => context));
  import NotchSettings from "./NotchSettings.svelte";
</script>
<SettingsFrame {context}>
 {#snippet children(settings,saving,save)}
  <NotchSettings {context} options={settings.preferences.notch} {saving} onsave={(options,hidden) => save(() => client.setNotchSettings(options,hidden))}/>
 {/snippet}
</SettingsFrame>
