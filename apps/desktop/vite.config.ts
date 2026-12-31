import { svelte } from "@sveltejs/vite-plugin-svelte";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

// 协议类型的唯一来源：仓库根的 protocol/ts。前端不手写模型，
// 报告、事件与控制面状态全从这里引（alias `$protocol`）。
const protocolTypes = fileURLToPath(new URL("../../protocol/ts", import.meta.url));

export default defineConfig({
  plugins: [svelte()],
  resolve: {
    dedupe: ["svelte"],
    alias: {
      $protocol: protocolTypes,
      "lunar-typescript": fileURLToPath(new URL("./node_modules/lunar-typescript", import.meta.url)),
    },
  },
  server: {
    // Tauri 的 devUrl 写死了这个端口，被占就该报错而不是换一个。
    port: 1420,
    strictPort: true,
    // protocol/ts 在项目根之外，不放行 dev server 读不到它。
    fs: {
      allow: [".", protocolTypes, fileURLToPath(new URL("../../plugins", import.meta.url)), fileURLToPath(new URL("../../packages", import.meta.url))],
    },
  },
  build: {
    // 桌面壳的 webview 是自带的，不必迁就老浏览器。
    target: "esnext",
  },
});
