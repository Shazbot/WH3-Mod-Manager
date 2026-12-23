import * as THREE from "three";
import { describe, expect, it, vi } from "vitest";

import { createTimeSlicer, hashGeometry } from "../src/visuals/previewScheduling";

const geometry = (bytes: number[], offset = 0) => {
  const buffer = new Uint8Array(bytes.length + offset);
  buffer.set(bytes, offset);
  const result = new THREE.BufferGeometry();
  result.setAttribute("color", new THREE.BufferAttribute(buffer.subarray(offset), 1));
  return result;
};
const bytes = Array.from({ length: 11 }, (_, index) => index);

describe("preview geometry key", () => {
  it("is equal for equal data wherever it sits in its buffer", () => {
    expect(hashGeometry(geometry(bytes, 4))).toBe(hashGeometry(geometry(bytes)));
  });

  it("differs when any byte differs, the ones past the last whole word included", () => {
    const key = hashGeometry(geometry(bytes));
    for (let index = 0; index < bytes.length; index += 1) {
      const changed = bytes.slice();
      changed[index] += 1;
      expect(hashGeometry(geometry(changed)), `byte ${index}`).not.toBe(key);
    }
  });
});

describe("preview time slicer", () => {
  it("yields to the event loop only once a slice is used up", async () => {
    let now = 0;
    vi.spyOn(performance, "now").mockImplementation(() => now);
    const nextSlice = createTimeSlicer(10);
    let timerRan = false;
    setTimeout(() => (timerRan = true), 0);

    now = 5;
    await nextSlice();
    expect(timerRan).toBe(false);
    now = 15;
    await nextSlice();
    expect(timerRan).toBe(true);
    vi.restoreAllMocks();
  });
});
