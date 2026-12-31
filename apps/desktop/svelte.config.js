import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

export default {
  // `<script lang="ts">` 要它才认得 TypeScript。
  preprocess: vitePreprocess(),
};
