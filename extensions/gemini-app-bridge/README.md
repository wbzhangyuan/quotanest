# QuotaNest Gemini App 浏览器桥接扩展

本扩展在您日常已登录 `https://gemini.google.com` 的 Chromium 浏览器内低频只读 Gemini App 用量，并将**纯数值额度窗口**（5 小时 / 每周已用比例与重置时间、套餐档位）单向推送至本机 QuotaNest 桌面端（`http://127.0.0.1:47835`）。

## 安全边界

- **零 Cookie / Token 离开浏览器**：仅传纯数值 JSON，不读取也不发送任何登录凭证或对话内容。
- **默认保守低频**：默认每 5 分钟同步一次（可选 2 / 5 / 10 / 15 分钟），遇到 HTTP 429 自动指数退避（10 → 20 → 30 分钟）。
- **仅限本机回环**：QuotaNest 桌面端仅监听 `127.0.0.1:47835`，且仅放行浏览器扩展 `Origin`。

## 安装方法（Chrome / Brave / Edge）

1. 确保本机已启动 QuotaNest 桌面端（`v0.10.0+`）。
2. 在浏览器打开扩展管理页：`chrome://extensions`（或 `edge://extensions` / `brave://extensions`）。
3. 开启右上角 **开发者模式（Developer mode）**。
4. 点击 **加载已解压的扩展程序（Load unpacked）**，选择本目录：`extensions/gemini-app-bridge`。
5. 确认浏览器已登录 `https://gemini.google.com`，点击扩展图标中的 **立即刷新**，QuotaNest 弹窗与主界面即可立即显示 **Gemini App** 额度卡片。

## 运行单测

```sh
node --test extensions/gemini-app-bridge/gemini.test.mjs
```
