import { describe, expect, it } from "vitest";
import { countBadge, formatBytes, formatCompact, formatCount, formatDuration } from "./format";

describe("format", () => {
  it("formats byte sizes in binary units with sensible precision", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1023 B");
    expect(formatBytes(1536)).toBe("1.50 KB");
    expect(formatBytes(524_288_145)).toBe("500 MB");
    expect(formatBytes(763_392_696)).toBe("728 MB");
    expect(formatBytes(2 * 1024 ** 3)).toBe("2.00 GB");
  });

  it("groups and compacts counts", () => {
    expect(formatCount(1121341)).toBe("1,121,341");
    expect(formatCompact(9999)).toBe("9,999");
    expect(formatCompact(28_031_888)).toBe("28.0M");
    expect(formatCompact(250_000)).toBe("250K");
  });

  it("formats durations", () => {
    expect(formatDuration(631)).toBe("631 ms");
    expect(formatDuration(1434)).toBe("1.43 s");
  });

  it("builds count badges", () => {
    expect(countBadge("object", 3)).toBe("{3}");
    expect(countBadge("array", 1121339)).toBe("[1,121,339]");
  });
});
