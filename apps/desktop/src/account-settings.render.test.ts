import { describe, expect, it } from "vitest";
import { render } from "svelte/server";
import AccountSettings from "./AccountSettings.svelte";
import AccountDialog from "./AccountDialog.svelte";

describe("账号管理的未接入状态", () => {
  it("不把未登录与未知绑定状态伪装成真实账号", () => {
    const html = render(AccountSettings).body;
    expect(html).toContain("未登录");
    expect(html).toContain("绑定信息暂不可用");
    expect(html).toMatch(/<button[^>]*disabled[^>]*>退出登录<\/button>/);
    expect(html).not.toContain("已绑定");
    expect(html).toContain("接入服务后才能保存到账号");
  });
  it("切换账号沿用登录表单", () => {
    const html = render(AccountDialog, { props: { intent: "switch", onclose: () => {} } }).body;
    expect(html).toContain("切换 QuotaNest 账号");
    expect(html).toContain('type="email"');
    expect(html).toContain('type="password"');
  });
});
