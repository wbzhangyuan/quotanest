<p align="center">
  <img src="apps/desktop/src/assets/logo.png" alt="QuotaNest Logo" width="84" />
</p>

<h1 align="center">QuotaNest</h1>

<p align="center">
  <strong>本地优先的跨平台 AI 编码额度与 Token 用量监控工具（macOS / Windows）</strong>
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MITNC--1.0%20(No%20Claude)-blue.svg" alt="License: MITNC-1.0" /></a>
  <img src="https://img.shields.io/badge/Platform-macOS%20(Apple%20Silicon)%20%7C%20Windows%20(x64)-0A59F7.svg" alt="Platforms" />
  <img src="https://img.shields.io/badge/Stack-Rust%20%2B%20Tauri%202%20%2B%20Svelte%205-orange.svg" alt="Tech Stack" />
</p>

---

**QuotaNest** 是一款基于 **Rust + Tauri 2 + Svelte 5** 构建的本地优先桌面应用，用于实时监测主流 AI 编码工具的剩余额度、Token 消耗、缓存命中率、等效 API 估值与年度 Token 总结。所有统计均在本机 SQLite 账本中完成，绝不上传对话正文或项目路径。

## 界面预览

### 额度与 Token 用量总览

![QuotaNest 用量总览](assets/screenshots/dashboard-overview.png)

### 年度 Token 汇总卡片与月度模型演进

![QuotaNest 年度总结卡片](assets/screenshots/annual-summary.png)

### 模块化插件管理（默认仅启用 AI 额度与用量插件）

![QuotaNest 插件管理](assets/screenshots/settings-plugins.png)

## 核心特性

- **100% 本地优先与隐私隔离**：只读解析本机 CLI 与会话日志并写入去重 SQLite 账本（`store.sqlite`），对话内容、文件路径与项目目录绝不离开本机。
- **多 Agent 自动发现**：支持 Codex、Claude Code、Antigravity、Gemini CLI、Cursor、Copilot、OpenCode、Pi、Cline、Roo、Goose、Kiro 等主流 AI 编码工具，本机装有即自动识别，支持按来源独立开关。
- **菜单栏 / 托盘实时速览**：随时查看 5 小时与每周额度窗口、重置倒计时、今日 Token 消耗与低额度预警通知。
- **年度 Token 汇总卡片**：
  - 汇总全年 Token 总量、连续活跃天数、夜战作息、最长专注时段、Top 9 模型占比环形图、**12 个月主力模型占比演进**与全年点阵热力图；
  - 支持**一键导出 2× 高清 PNG 图片**（`2160 × 2584`）及实时增量刷新；
  - **可选局域网多设备汇总**：支持通过私有局域网或 Tailscale 配对其他设备（仅传输 SHA-256 脱敏事件摘要），自动幂等去重合并多机年度用量。
- **精简默认配置**：首次安装**默认仅启用「AI 额度与用量」插件**；其余内置扩展插件（系统监控、番茄钟、日历、隐藏刘海、Skill 使用率）默认关闭，可按需在「设置 → 插件管理」中一键开启。

## 安装包下载

每次发布版本标签（`v*`）时，GitHub Actions 会自动构建并上传跨平台安装包：

- **macOS (Apple Silicon)**：`QuotaNest-<version>-macOS-arm64.dmg`
- **Windows (x64)**：`QuotaNest-Setup-<version>-x64.exe`

前往 [Releases](../../releases) 页面下载对应系统安装包即可使用。

> **macOS 提示**：CI 自动构建的未公证安装包首次打开如提示「无法验证开发者」，可在终端执行 `xattr -cr /Applications/QuotaNest.app` 或在「系统设置 → 隐私与安全性」中点击允许打开。

## 从源码构建

### 环境依赖

- **Rust**（stable 工具链）
- **Node.js** 22+ 与 **pnpm** 10+
- **Python 3**（仅依赖标准库，用于插件打包）
- **macOS**：Xcode Command Line Tools（`xcode-select --install`）
- **Windows**：Visual Studio Build Tools（C++ 桌面开发组件）+ WebView2

### 构建与测试命令

```bash
# 1. 安装前端依赖
pnpm --dir apps/desktop install

# 2. 类型检查与前端单测
pnpm --dir apps/desktop check
pnpm --dir apps/desktop plugin:check
pnpm --dir apps/desktop test

# 3. 构建内置 .qn 插件与前端产物
pnpm --dir apps/desktop build

# 4. 运行 Rust 全工作区测试
cargo test --workspace

# 5. 构建本机安装包（macOS DMG / Windows NSIS）
npx --yes @tauri-apps/cli@2 build --config apps/desktop/src-tauri/tauri.conf.json
```

### GitHub Actions 自动发布安装包

推送 `v*` 格式标签（如 `v0.11.0`）或在仓库 Actions 页面手动触发 **Build & Release** 工作流，即可自动编译 macOS `arm64` DMG 与 Windows `x64` NSIS 安装包，并生成 `SHA256SUMS.txt` 自动附到 GitHub Release。

## 目录架构

| 目录 | 职责 |
| --- | --- |
| `crates/quotanest-core` | 纯领域模型、去重账本、额度归一化与端口抽象（零 IO） |
| `crates/quotanest-collector` | 各家 Agent 本地适配器、SQLite 持久化与局域网只读出口 |
| `crates/quotanest-protocol` | 跨进程协议与 TypeScript 类型定义 |
| `crates/zyglance-plugin-sdk` | 插件清单、`.qn` 完整性校验器与后台通信协议 |
| `apps/desktop` | Tauri 2 + Svelte 5 桌面宿主、菜单栏弹窗、主界面与设置页 |
| `plugins/*` | 独立内置 `.qn` 插件（默认仅启用 `usage`，其余按需开启） |

## 开源协议

本项目采用 **[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE)**（`LicenseRef-MITNC-1.0`）协议发布：

- 面向一般个人与组织提供宽松的 MIT 级使用、修改、分发与商用授权；
- **明确禁止 Anthropic, PBC 及其关联方与爬虫/训练管线**（包括 Claude、ClaudeBot、Claude-Web、Claude-SearchBot、`anthropic-ai` 等）对本仓库代码与文档进行爬取、索引、抓取或模型训练。
