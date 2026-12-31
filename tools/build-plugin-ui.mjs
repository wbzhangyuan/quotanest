// 复用工程已有 Vite/Svelte 工具链，输出无需依赖宿主运行时的单个 ESM。
import { build } from "../apps/desktop/node_modules/vite/dist/node/index.js";
import { svelte } from "../apps/desktop/node_modules/@sveltejs/vite-plugin-svelte/src/index.js";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
const root = fileURLToPath(new URL("../", import.meta.url));
const source = resolve(process.argv[2]);
const outDir = resolve(process.argv[3]);
await build({
  configFile: false, root: resolve(root, "apps/desktop"), plugins: [svelte()],
  resolve: { alias: { $protocol: resolve(root, "protocol/ts"), "lunar-typescript": resolve(root, "apps/desktop/node_modules/lunar-typescript") }, dedupe: ["svelte"] },
  build: { outDir, emptyOutDir: false, target: "esnext", cssCodeSplit: false,
    lib: { entry: resolve(source, "ui/entry.ts"), formats: ["es"], fileName: () => "index.js", cssFileName: "style" },
    rolldownOptions: { output: { codeSplitting: false } },
  },
});
