import { mount as svelteMount, unmount } from "svelte";
import type { PluginContext } from "../../../packages/plugin-sdk/src";
import Timer from "./Timer.svelte";
import Report from "./Report.svelte";
import Preferences from "./Preferences.svelte";

export function mount(target: HTMLElement, context: PluginContext) {
  const component = context.contribution.id === "timer" ? Timer : context.contribution.id === "report" ? Report : Preferences;
  const app = svelteMount(component, { target, props: { context, timeZone: context.timeZone } });
  return () => unmount(app);
}
