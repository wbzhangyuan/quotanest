<script lang="ts">
  import type { ComponentProps } from "svelte";
  import Component from "../../../plugins/usage/ui/PopoverUsage.svelte";
  import { legacyContext } from "./lib/plugin-legacy";
  let props: Omit<ComponentProps<typeof Component>, "context"> = $props();
</script>
<Component {...props} context={legacyContext()}/>
