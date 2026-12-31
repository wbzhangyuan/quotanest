<script lang="ts">
 import type { ComponentProps } from "svelte";
 import Component from "../../../packages/plugin-ui/src/QuotaRow.svelte";
 let props: ComponentProps<typeof Component> = $props();
</script>
<Component {...props}/>
