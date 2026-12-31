import { mount, tick, unmount } from "svelte";
import { expect, it, vi } from "vitest";
import EnvironmentSettings from "./EnvironmentSettings.svelte";
import { environmentCheck } from "./ipc";
import type { Check } from "$protocol/Check";

vi.mock("./ipc", () => ({ environmentCheck: vi.fn() }));

it("自动检测、防重复、失败保留结果并可重试，缺少可选客户端不算启动失败", async () => {
  const api = vi.mocked(environmentCheck);
  let finish!: (rows: Check[]) => void;
  api.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
    .mockRejectedValueOnce(new Error("private-error"))
    .mockResolvedValueOnce([{ group: "Codex", label: "客户端", state: "optional", detail: "未检测到" }]);
  const view = mount(EnvironmentSettings, { target: document.body, props: { onopen: vi.fn() } });
  try {
    await tick();
    const button = document.querySelector("button")!;
    expect(button.disabled).toBe(true);
    button.click();
    expect(api).toHaveBeenCalledTimes(1);
    finish([{ group: "应用运行", label: "采集服务", state: "blocked", detail: "端口占用" }]);
    await tick();
    await tick();
    expect(document.body.textContent).toContain("端口占用");
    expect(document.body.textContent).toContain("1 项需处理");
    expect(document.querySelector('[role="status"]')?.textContent).toContain("应用运行");
    button.click();
    await tick();
    await tick();
    expect(document.querySelector('[role="alert"]')?.textContent).toContain("上次结果");
    expect(document.body.textContent).not.toContain("private-error");
    button.click();
    await tick();
    await tick();
    expect(document.body.textContent).toContain("未发现可采集的客户端");
    expect(document.body.textContent).not.toContain("端口占用");
    expect(document.querySelector('[role="alert"]')).toBeNull();
  } finally { await unmount(view); }
});
