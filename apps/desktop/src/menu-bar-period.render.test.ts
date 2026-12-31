import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import MenuBarPeriodPicker from "./MenuBarPeriodPicker.svelte";
import type { MenuBarQuotaPeriod } from "$protocol/MenuBarQuotaPeriod";

function picker(options: MenuBarQuotaPeriod[], preferred: MenuBarQuotaPeriod = "fiveHour", disabled = false) {
  return render(MenuBarPeriodPicker, { props: { vendor: "codex", label: "Codex", options, preferred, disabled, onchange: () => {} } }).body;
}

describe("菜单栏周期按账号可用额度显示", () => {
  it("只有周额度时禁用 5 小时并明确提示实际周期", () => {
    const html = picker(["weekly"]);
    expect(html).toMatch(/<button[^>]*disabled[^>]*aria-pressed="false"[^>]*>5 小时/);
    expect(html).toMatch(/<button[^>]*aria-pressed="true"[^>]*>整周/);
    expect(html).toContain("当前账号仅提供周额度");
    expect(html).toContain('popovertarget="period-hint-codex"');
    expect(html).toContain('popover="auto"');
    expect(html).toContain('aria-expanded="false"');
  });
  it("仅短窗口时纠正旧周偏好，两个窗口时保留周偏好", () => {
    expect(picker(["fiveHour"], "weekly")).toMatch(/aria-pressed="true"[^>]*>5 小时/);
    const html = picker(["fiveHour", "weekly"], "weekly");
    expect(html).toMatch(/aria-pressed="true"[^>]*>整周/);
    expect(html).not.toContain("disabled");
    expect(html).not.toContain("仅提供");
    expect(html).not.toContain("popovertarget");
  });
  it("未获取数据时两个选项均禁用且无选中，不宣称账号不支持", () => {
    const html = picker([]);
    expect((html.match(/ disabled/g) ?? []).length).toBe(2);
    expect(html).not.toContain('aria-pressed="true"');
    expect(html).toContain("额度信息待获取");
    expect(html).toMatch(/<button[^>]*aria-label="Codex 额度周期说明"[^>]*>/);
    expect(html).not.toContain("仅提供");
  });
  it("保存期间禁用已有周期", () => {
    expect((picker(["fiveHour", "weekly"], "fiveHour", true).match(/ disabled/g) ?? []).length).toBe(2);
  });
});
