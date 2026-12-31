import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

// 默认用 Node 跑纯函数和 Svelte 服务端渲染测试；实际组件交互用例单独指定 jsdom。
//
// 时区在这里钉死：`todayTokens` 的「本地零点」与 `resetLabel` 的「本地星期」
// 按机器时区会给出不同答案，不钉的话在 UTC 的 CI 上是另一套结果。
// 两处都设：配置在主进程里先改 `process.env`，worker 继承；`test.env` 再兜一次。
process.env.TZ = "Asia/Shanghai";

const protocolTypes = fileURLToPath(new URL("../../protocol/ts", import.meta.url));

export default defineConfig({
  plugins: [svelte({ compilerOptions: { hmr: false } })],
  resolve: {
    dedupe: ["svelte", "lunar-typescript"],
    alias: {
      $protocol: protocolTypes,
    },
  },
  test: {
    env: {
      TZ: "Asia/Shanghai",
    },
    projects: [
      {
        extends: true,
        test: { name: "node", include: ["src/**/*.test.ts"], exclude: ["src/**/*.interaction.test.ts"], environment: "node" },
      },
      {
        extends: true,
        resolve: { conditions: ["browser", "module", "development|production"] },
        test: {
          name: "interaction", include: ["src/**/*.interaction.test.ts"], environment: "jsdom",
          server: { deps: { inline: ["svelte"] } },
        },
      },
    ],
  },
});
