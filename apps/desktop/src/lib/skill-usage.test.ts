import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import SkillUsageDashboard from "../../../../plugins/skill-usage/ui/Dashboard.svelte";
import { buildCsv, formatDateTime, statusLabels, type SkillRow } from "../../../../plugins/skill-usage/ui/lib/types";
import type { PluginContext } from "../../../../packages/plugin-sdk/src";

describe("skill-usage 前端辅助函数", () => {
  it("CSV 导出包含 UTF-8 BOM、表头与正确转义字段", () => {
    const rows: SkillRow[] = [
      {
        name: "custom-seo",
        groupId: "self",
        group: "自建 (custom-*)",
        sourceDetail: null,
        sessions: 12,
        calls: 20,
        agy: 8,
        codex: 3,
        claude: 1,
        agyCalls: 14,
        codexCalls: 4,
        claudeCalls: 2,
        maint: 1,
        lastUsedAt: "2026-12-20T08:30:00Z",
        status: "high",
      },
      {
        name: "workers,extra",
        groupId: "gemini-plugin",
        group: "Gemini 插件",
        sourceDetail: 'cloud"flare',
        sessions: 0,
        calls: 0,
        agy: 0,
        codex: 0,
        claude: 0,
        agyCalls: 0,
        codexCalls: 0,
        claudeCalls: 0,
        maint: 0,
        lastUsedAt: null,
        status: "unused",
      },
    ];
    const csv = buildCsv(rows, "Asia/Shanghai");
    expect(csv.startsWith("\uFEFF")).toBe(true);
    expect(csv).toContain("Skill 名称,来源分组,子来源,状态");
    expect(csv).toContain("custom-seo,自建 (custom-*),,高频,12,20,8,3,1,14,4,2,1,");
    expect(csv).toContain('"workers,extra",Gemini 插件,"cloud""flare",零调用,0,0,0,0,0,0,0,0,0,');
  });

  it("状态标签覆盖全部五类并优雅处理空时间", () => {
    expect(Object.values(statusLabels)).toEqual(["高频", "常规", "低频", "仅维护改动", "零调用"]);
    expect(formatDateTime(null, "UTC")).toBe("—");
    expect(formatDateTime("not-a-date", "UTC")).toBe("—");
    expect(formatDateTime("2026-12-20T08:30:00Z", "UTC")).toContain("2026");
  });

  it("嵌入主界面时默认不重复渲染同名「Skill 使用率」标题", () => {
    const context: PluginContext = {
      pluginId: "skill-usage",
      contribution: { id: "dashboard", slot: "dashboard", title: "Skill 使用率", icon: "layers", order: 60 },
      timeZone: "Asia/Shanghai",
      command: async () => null as never,
      listen: async () => () => {},
    };
    const html = render(SkillUsageDashboard, { props: { context, timeZone: "Asia/Shanghai" } }).body;
    expect(html).not.toMatch(/<h2[^>]*>Skill 使用率<\/h2>/);
    expect(html).toContain("导出 CSV");
    expect(html).toContain("近 30 天");
  });
});
