<script lang="ts">
  import { onMount } from "svelte";
  import type { MountSlotFilter, PluginContext, Slot } from "../../../packages/plugin-sdk/src";
  let { context, slot, filter }: { context: PluginContext; slot: Slot; filter?: MountSlotFilter } = $props();
  let target: HTMLDivElement;
  onMount(() => context.mountSlot?.(target, slot, filter));
</script>
<div bind:this={target}></div>
