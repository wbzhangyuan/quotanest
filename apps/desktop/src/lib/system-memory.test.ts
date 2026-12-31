import { describe, expect, it } from "vitest";
import { memoryText } from "../../../../plugins/system/ui/memory";

describe("内存容量", () => {
  it("区分缺失和真实零，并换算 MB 与 GB", () => {
    expect(memoryText(null)).toBe("—");
    expect(memoryText(undefined)).toBe("—");
    expect(memoryText(Number.NaN)).toBe("—");
    expect(memoryText(-1)).toBe("—");
    expect(memoryText(0)).toBe("0 MB");
    expect(memoryText(512 * 1024 ** 2)).toBe("512 MB");
    expect(memoryText(1.5 * 1024 ** 3)).toBe("1.5 GB");
  });
});
