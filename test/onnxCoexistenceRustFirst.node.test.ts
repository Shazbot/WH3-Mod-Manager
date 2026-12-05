import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { loadedRuntimeLibraries, runWithNode, runWithRust, runtimePath } from "./helpers/onnxCoexistence";

// One process per test file: the Rust ONNX runtime loads first here, onnxruntime-node second.
const available = process.platform === "win32" && getNativeBinding() !== undefined;

describe.skipIf(!available)("ONNX Runtime: Rust first, then onnxruntime-node (S7-5 coexistence b and c)", () => {
  it("gives the same bits, loads one runtime library, and Rust twice with one path agrees", async () => {
    const fromRust = await runWithRust();
    expect(fromRust).toHaveLength(4);
    const before = loadedRuntimeLibraries();
    expect(before).toEqual([path.resolve(runtimePath()).toLowerCase()]);

    expect(await runWithRust()).toEqual(fromRust);
    const fromNode = await runWithNode();
    expect(fromNode).toEqual(fromRust);
    expect(await runWithRust()).toEqual(fromRust);

    expect(loadedRuntimeLibraries()).toEqual(before);
  });

  it("refuses a second, different runtime path instead of loading another library", async () => {
    await expect(runWithRust("C:\\does\\not\\exist\\onnxruntime.dll")).rejects.toThrow(/already loaded/);
  });
});
