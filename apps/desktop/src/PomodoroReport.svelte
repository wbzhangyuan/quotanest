<script lang="ts">import PluginSlots from "./PluginSlots.svelte"; let { timeZone }: { timeZone: string | null } = $props();</script>
<PluginSlots slot="dashboard" {timeZone}/>
