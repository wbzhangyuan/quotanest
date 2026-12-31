import { describe, expect, it } from "vitest";
import { settingsSidebarLimit } from "./settings-sidebar";

describe("设置窗口侧栏宽度上限", () => {
  it("最小窗口及 850px 以下留出两列插件所需的空间", () => {
    expect(settingsSidebarLimit(720)).toBe(184);
    expect(settingsSidebarLimit(849)).toBe(184);
  });

  it("恢复到 850px 及以上后允许重新显示记忆宽度", () => {
    expect(settingsSidebarLimit(850)).toBe(320);
    expect(settingsSidebarLimit(1280)).toBe(320);
    expect(settingsSidebarLimit(0)).toBe(320);
  });
});
