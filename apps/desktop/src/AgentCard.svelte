<script lang="ts">
 import type { ComponentProps } from "svelte";
 import Component from "../../../packages/plugin-ui/src/AgentCard.svelte";
 let props: ComponentProps<typeof Component> = $props();
</script>
<Component {...props}/>
