import { describe, expect, it } from "vitest";
import { searchSettings, settingEntries, settingsPages } from "./settings-catalog";

describe("全局设置搜索", () => {
  it("开源致谢可搜索，名称由来定位到合并后的简介", () => {
    expect(searchSettings("GitHub")[0]).toMatchObject({ page: "about", target: '[aria-labelledby="about-open-source"]' });
    expect(searchSettings("名称由来")[0]).toMatchObject({ page: "about", target: '[aria-labelledby="about-introduction"]' });
  });
  it("不依赖插件即可搜索环境检测与 ChatGPT 诊断", () => {
    for (const keyword of ["环境检测", "ChatGPT", "日志 权限"]) {
      expect(searchSettings(keyword)[0].page).toBe("environment");
      expect(searchSettings(keyword)[0].pluginId).toBeUndefined();
    }
  });
  it("目录覆盖全部分类且定位标识不重复", () => {
    expect(new Set(settingEntries.map(item => item.id)).size).toBe(settingEntries.length);
    expect(new Set(settingEntries.map(item => item.page))).toEqual(new Set(settingsPages.map(item => item.id)));
    expect(searchSettings("  ")).toEqual(settingEntries);
  });
  it("隐藏刘海和参考软件选项可从全局搜索定位", () => {
    expect(searchSettings("Say No to Notch").map(item => item.id)).toEqual(["notch-hidden"]);
    expect(searchSettings("始终隐藏刘海")[0]).toMatchObject({ page: "plugins", pluginId: "notch", target: '[data-plugin-settings="notch"] [data-setting="notch-alwaysHide"]' });
    for (const label of ["窗口始终置顶", "显示菜单栏图标", "显示 Dock 图标", "登录时启动", "启动时显示窗口"]) {
      const results = searchSettings(label);
      expect(results).toHaveLength(1);
      expect(results[0]).toMatchObject({ page: "general", category: "通用" });
      expect(results[0].pluginId).toBeUndefined();
      expect(results[0].target).toMatch(/^\[data-setting="notch-/);
    }
  });
  it("来源名称跨分类返回，分类关键词能区分相同名称", () => {
    expect(searchSettings("codex").map(item => item.page)).toEqual(["plugins", "plugins", "plugins", "plugins"]);
    expect(searchSettings("弹窗 Codex").map(item => item.id)).toEqual(["popover-codex"]);
    expect(searchSettings("主界面 Codex").map(item => item.id)).toEqual(["dashboard-codex"]);
    expect(searchSettings("弹窗 Antigravity").map(item => item.id)).toEqual(["popover-antigravity"]);
    expect(searchSettings("主界面 Antigravity").map(item => item.id)).toEqual(["dashboard-antigravity"]);
    expect(searchSettings("弹窗 Fable").map(item => item.id)).toEqual(["popover-claude"]);
    expect(searchSettings("任务栏   Codex").map(item => item.id)).toEqual(["menu-codex", "period-codex"]);
  });
  it("大小写和全角兼容，按名称优先定位", () => {
    expect(searchSettings(" ｃｐｕ ")[0].id).toBe("system-cpu");
    expect(searchSettings("账号名称")[0].id).toBe("name");
    expect(searchSettings("内存")[0].id).toBe("system-ram");
  });
  it("番茄钟和日历显示搜索进入对应插件设置", () => {
    const result = searchSettings("番茄钟");
    expect(result).toHaveLength(1);
    expect(result[0]).toMatchObject({ page: "plugins", pluginId: "pomodoro", target: '[data-plugin-settings="pomodoro"] [data-setting="plugin-display-pomodoro"]' });
    expect(searchSettings("弹窗 番茄钟")[0].page).toBe("plugins");
    expect(searchSettings("日历").some(item => item.id === "popover-calendar" && item.page === "plugins")).toBe(true);
  });
  it("插件设置全部定位到本插件，宿主总开关和间距仍独立", () => {
    expect(searchSettings("上传速度数据长度")[0]).toMatchObject({ page: "plugins", pluginId: "system" });
    expect(searchSettings("显示农历")[0]).toMatchObject({ page: "plugins", pluginId: "calendar" });
    expect(searchSettings("文字预警变色")[0]).toMatchObject({ page: "plugins", pluginId: "usage" });
    expect(searchSettings("任务栏显示")[0]).toMatchObject({ page: "menu" });
    expect(searchSettings("项目间距")[0]).toMatchObject({ page: "menu" });
    expect(searchSettings("启用预警通知")[0]).toMatchObject({ page: "notifications" });
    expect(searchSettings("启用预警通知")[0].pluginId).toBeUndefined();
    expect(settingsPages.map(page => page.id)).toEqual(["general", "account", "menu", "notifications", "plugins", "environment", "about"]);
  });
  it("跨词匹配均需满足，无结果不返回无关项", () => {
    expect(searchSettings("任务栏 时区")).toEqual([]);
    expect(searchSettings("not-a-setting")).toEqual([]);
  });
  it("搜索分类可展开正确的 AI 标签，空规则及条件字段保留回退定位", () => {
    for (const [label, tab] of [["弹窗显示", "display"], ["主界面显示", "dashboard-display"], ["AI 额度预警规则", "alerts"]]) {
      expect(searchSettings(label)[0]).toMatchObject({
        page: "plugins",
        pluginId: "usage",
        target: `[data-plugin-settings="usage"] [data-preference-tab="${tab}"]`,
      });
    }
    expect(searchSettings("预警阈值")[0].fallback).toBe('[data-plugin-settings="usage"] .rules-page');
    expect(searchSettings("获取频率")[0]).toMatchObject({ page: "plugins", pluginId: "usage" });
    expect(searchSettings("大周参考日期")[0].fallback).toBe('[data-plugin-settings="calendar"] [data-setting="calendar-schedule"]');
  });
});
