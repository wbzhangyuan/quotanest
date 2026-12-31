<script lang="ts">
  import type { ComponentProps } from "svelte";
  import Component from "../../../packages/plugin-ui/src/DashboardQuota.svelte";
  let props: ComponentProps<typeof Component> = $props();
</script>
<Component {...props} />
