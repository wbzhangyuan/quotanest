<script lang="ts">
  // 三个窗口共用一个 Vite 入口，按窗口 label 分页。
  import Settings from "./Settings.svelte";
  import Popover from "./Popover.svelte";
  import Dashboard from "./PluginDashboard.svelte";
  import { windowLabel, pendingWidget, onWidgetConfigure } from "./ipc";
  import { onMount } from "svelte";
  import WidgetDialog from "./WidgetDialog.svelte";

  const label = windowLabel();
  document.documentElement.dataset.window = label;
  let widgetKind = $state<string | null>(null);
  onMount(() => {
    if (label !== "main") return;
    let mounted = true;
    let unlisten: (() => void) | undefined;
    const receive = async () => {
      const kind = await pendingWidget();
      if (mounted && kind) widgetKind = kind;
    };
    onWidgetConfigure(() => { void receive(); }).then(off => {
      if (!mounted) { off(); return; }
      unlisten = off;
      void receive();
    }).catch(console.error);
    return () => { mounted = false; unlisten?.(); };
  });
</script>

{#if label === "popover"}
  <Popover />
{:else if label === "settings"}
  <Settings />
{:else}
  <Dashboard />
{/if}

{#if widgetKind}{#key widgetKind}<WidgetDialog kind={widgetKind} onclose={() => widgetKind = null} />{/key}{/if}
