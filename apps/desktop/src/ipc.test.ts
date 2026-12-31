import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const native = vi.hoisted(() => ({
  isTauri: vi.fn(() => true),
  setSize: vi.fn(async () => {}),
  currentMonitor: vi.fn(async () => ({ scaleFactor: 2, workArea: { size: { height: 1200 } } })),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: native.isTauri }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
  currentMonitor: native.currentMonitor,
  getCurrentWindow: () => ({
    scaleFactor: async () => 2,
    innerSize: async () => ({ toLogical: () => ({ width: 380 }) }),
    setSize: native.setSize,
  }),
}));
import { fitWindowHeight } from "./ipc";

describe("弹窗按额度内容调整高度", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    native.isTauri.mockReturnValue(true);
    vi.stubGlobal("document", { documentElement: { style: { setProperty: vi.fn() } } });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("增加或移除额度行后高度都能跟随变化，宽度保持不变", async () => {
    await fitWindowHeight(510.2);
    await fitWindowHeight(418);
    expect(native.setSize.mock.calls.map((args: unknown[]) => args[0])).toEqual([
      expect.objectContaining({ width: 380, height: 511 }),
      expect.objectContaining({ width: 380, height: 418 }),
    ]);
  });
  it("Retina 屏幕换算逻辑高度，超出工作区时限制高度供内容区滚动", async () => {
    await fitWindowHeight(1000);
    expect(native.setSize).toHaveBeenCalledWith(expect.objectContaining({ width: 380, height: 568 }));
    expect(document.documentElement.style.setProperty).toHaveBeenCalledWith("--popover-max-height", "568px");
  });
  it("浏览器验收不调用原生窗口接口", async () => {
    native.isTauri.mockReturnValue(false);
    await fitWindowHeight(510);
    expect(native.currentMonitor).not.toHaveBeenCalled();
    expect(native.setSize).not.toHaveBeenCalled();
  });
});
