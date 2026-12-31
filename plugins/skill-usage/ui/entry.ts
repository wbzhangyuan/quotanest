import { mount as svelteMount, unmount } from "svelte";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import Dashboard from "./Dashboard.svelte";
import Settings from "./Settings.svelte";

export function mount(target: HTMLElement, context: PluginContext) {
  const component = context.contribution.id === "preferences" ? Settings : Dashboard;
  const app = svelteMount(component, {
    target,
    props: { context, timeZone: context.timeZone },
  });
  return () => unmount(app);
}
