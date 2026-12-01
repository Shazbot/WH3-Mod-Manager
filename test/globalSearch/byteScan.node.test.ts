import { describe, expect, it } from "vitest";

import { containsBytesInWindow } from "../../src/globalSearch/byteScan";
import { createSearchMatcher } from "../../src/globalSearch/matcher";

// The scanner of the global search is Rust (test/globalSearch/globalSearchNative.node.test.ts); this is the window test
// the streamed pack search (`searchInsidePacks`) still uses.
describe("containsBytesInWindow", () => {
  const matcher = createSearchMatcher("needle", { caseSensitive: true });

  it("finds UTF-8 and UTF-16LE text at both byte alignments", () => {
    expect(containsBytesInWindow(Buffer.from("xxneedlexx"), matcher, true, true)).toBe(true);
    expect(
      containsBytesInWindow(Buffer.concat([Buffer.from("xx"), Buffer.from("needle", "utf16le")]), matcher, true, true),
    ).toBe(true);
    expect(
      containsBytesInWindow(Buffer.concat([Buffer.from("x"), Buffer.from("needle", "utf16le")]), matcher, true, true),
    ).toBe(true);
    expect(containsBytesInWindow(Buffer.from("nothing here"), matcher, true, true)).toBe(false);
  });

  it("does not treat an internal window boundary as a whole-file anchor", () => {
    const start = createSearchMatcher("^needle", { regex: true });
    const end = createSearchMatcher("needle$", { regex: true });
    expect(containsBytesInWindow(Buffer.from("needlexx"), start, true, false)).toBe(true);
    expect(containsBytesInWindow(Buffer.from("needlexx"), start, false, false)).toBe(false);
    expect(containsBytesInWindow(Buffer.from("xxneedle"), end, false, true)).toBe(true);
    expect(containsBytesInWindow(Buffer.from("xxneedle"), end, false, false)).toBe(false);
  });
});
