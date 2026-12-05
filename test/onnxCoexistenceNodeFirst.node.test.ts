import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { loadedRuntimeLibraries, runWithNode, runWithRust, runtimePath } from "./helpers/onnxCoexistence";

// One process per test file: onnxruntime-node loads its runtime first here, the Rust ONNX runtime second.
const available = process.platform === "win32" && getNativeBinding() !== undefined;

describe.skipIf(!available)("ONNX Runtime: onnxruntime-node first, then Rust (S7-5 coexistence a)", () => {
  it("gives the same bits, loads one runtime library, and Rust twice agrees", async () => {
    const fromNode = await runWithNode();
    expect(fromNode).toHaveLength(4);
    const before = loadedRuntimeLibraries();
    expect(before).toHaveLength(1);

    const fromRust = await runWithRust();
    expect(fromRust).toEqual(fromNode);
    const again = await runWithRust();
    expect(again).toEqual(fromNode);
    expect(await runWithNode()).toEqual(fromNode);

    const after = loadedRuntimeLibraries();
    expect(after).toEqual(before);
    expect(after[0]).toBe(path.resolve(runtimePath()).toLowerCase());
  });
});
