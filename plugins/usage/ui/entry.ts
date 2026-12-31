import { mount as svelteMount, unmount } from "svelte";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import Preferences from "./Preferences.svelte";
import Popover from "./Popover.svelte";
import Dashboard from "./Dashboard.svelte";
export function mount(target: HTMLElement, context: PluginContext) {
  const component = context.contribution.id === "card" ? Popover : context.contribution.id === "workspace" ? Dashboard : Preferences;
  const app = svelteMount(component, { target, props: { context } });
  return () => unmount(app);
}
