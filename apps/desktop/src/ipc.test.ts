import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  isTauri: vi.fn(() => true),
  invoke: vi.fn(async (_cmd: string, _args?: unknown) => 568),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke, isTauri: native.isTauri }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ label: "popover" }),
}));
import { applyPopoverMaxHeight, fitWindowHeight } from "./ipc";

describe("弹窗按额度内容调整高度", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    native.isTauri.mockReturnValue(true);
    native.invoke.mockResolvedValue(568);
    vi.stubGlobal("document", { documentElement: { style: { setProperty: vi.fn() } } });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("增加或移除额度行后将向上取整的自然高度传给宿主并同步上限", async () => {
    expect(await fitWindowHeight(510.2)).toBe(568);
    expect(await fitWindowHeight(418)).toBe(568);
    expect(native.invoke.mock.calls).toEqual([
      ["fit_popover_height", { height: 511 }],
      ["fit_popover_height", { height: 418 }],
    ]);
    expect(document.documentElement.style.setProperty).toHaveBeenCalledWith("--popover-max-height", "568px");
  });
  it("切屏广播可立即收紧弹窗最大高度 CSS 变量", () => {
    applyPopoverMaxHeight(998.6);
    expect(document.documentElement.style.setProperty).toHaveBeenCalledWith("--popover-max-height", "998px");
  });
  it("浏览器验收不调用原生窗口接口", async () => {
    native.isTauri.mockReturnValue(false);
    expect(await fitWindowHeight(510)).toBe(720);
    expect(native.invoke).not.toHaveBeenCalled();
  });
});
