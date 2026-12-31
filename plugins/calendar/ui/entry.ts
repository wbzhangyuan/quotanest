import { mount as svelteMount, unmount } from "svelte";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import Preferences from "./Preferences.svelte";
export function mount(target: HTMLElement, context: PluginContext) {
  const component = Preferences;
  const app = svelteMount(component, { target, props: { context } });
  return () => unmount(app);
}
