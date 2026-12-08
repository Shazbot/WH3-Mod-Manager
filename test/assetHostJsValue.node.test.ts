import { describe, expect, it } from "vitest";
import { encodeAssetHostValue } from "../src/assetHostJsValue";

describe("encodeAssetHostValue", () => {
  it("preserves undefined, non-JSON numbers, and tag-shaped objects", () => {
    expect(encodeAssetHostValue({ value: undefined, nan: Number.NaN, negativeZero: -0 })).toEqual({
      value: { $undefined: true },
      nan: { $number: "NaN" },
      negativeZero: { $number: "-0" },
    });
    expect(encodeAssetHostValue({ $number: "user value" })).toEqual({ $object: { $number: "user value" } });
  });

  it("keeps a typed array's byte range in an attachment without copying it", () => {
    const source = new Uint8Array([9, 1, 2, 8]);
    const buffers: Uint8Array[] = [];

    expect(encodeAssetHostValue({ data: source.subarray(1, 3) }, buffers)).toEqual({ data: { $buffer: 0 } });
    expect(buffers).toHaveLength(1);
    expect(buffers[0].buffer).toBe(source.buffer);
    expect(buffers[0].byteOffset).toBe(1);
    expect([...buffers[0]]).toEqual([1, 2]);
  });
});
