<script lang="ts">
  import type { ComponentProps } from "svelte";
  import Component from "../../../plugins/calendar/ui/CalendarSettings.svelte";
  let props: ComponentProps<typeof Component> = $props();
</script>
<Component {...props} />
