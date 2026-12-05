import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
  onnxRuntimeLibraryCandidates,
  onnxRuntimeLibrarySegments,
  resolveOnnxRuntimeLibrary,
} from "../src/utility/onnxRuntimePath";

describe("where the Rust ONNX node finds the ONNX Runtime library", () => {
  it("names the library of each platform the package ships", () => {
    expect(onnxRuntimeLibrarySegments("win32", "x64")).toEqual(["bin", "napi-v6", "win32", "x64", "onnxruntime.dll"]);
    expect(onnxRuntimeLibrarySegments("linux", "x64")).toEqual([
      "bin",
      "napi-v6",
      "linux",
      "x64",
      "libonnxruntime.so.1",
    ]);
    expect(onnxRuntimeLibrarySegments("darwin", "arm64")).toEqual([
      "bin",
      "napi-v6",
      "darwin",
      "arm64",
      "libonnxruntime.1.dylib",
    ]);
    expect(onnxRuntimeLibrarySegments("freebsd", "x64")).toBeUndefined();
    expect(onnxRuntimeLibraryCandidates("/anywhere", "freebsd", "x64")).toEqual([]);
  });

  it("looks next to the bundle first: the packaged layout is .webpack/main beside .webpack/node_modules", () => {
    const bundle = path.join("app", "resources", "app", ".webpack", "main");
    const [packaged, headless, repository] = onnxRuntimeLibraryCandidates(bundle, "win32", "x64");
    expect(packaged).toBe(
      path.join(
        "app",
        "resources",
        "app",
        ".webpack",
        "node_modules",
        "onnxruntime-node",
        "bin",
        "napi-v6",
        "win32",
        "x64",
        "onnxruntime.dll",
      ),
    );
    expect(headless).toBe(
      path.join(
        "app",
        "resources",
        "app",
        "node_modules",
        "onnxruntime-node",
        "bin",
        "napi-v6",
        "win32",
        "x64",
        "onnxruntime.dll",
      ),
    );
    expect(repository).toContain(path.join("app", "resources", "node_modules"));
    // The first candidate that exists wins.
    const wanted = path.resolve(headless);
    expect(resolveOnnxRuntimeLibrary(bundle, (candidate) => candidate === wanted, "win32", "x64")).toBe(wanted);
    expect(resolveOnnxRuntimeLibrary(bundle, () => false, "win32", "x64")).toBeUndefined();
  });

  it("matches what webpack.main.config.js copies, so the packaged build needs no change", () => {
    const config = readFileSync(path.join(__dirname, "..", "webpack.main.config.js"), "utf8");
    // The package is copied to `../node_modules/onnxruntime-node` of the main output (.webpack/main), whole, except the
    // binaries of other platforms: the library of this platform stays.
    expect(config).toContain('from: "./node_modules/onnxruntime-node"');
    expect(config).toContain('to: "../node_modules/onnxruntime-node"');
    expect(config).toContain("**/bin/napi-v6/${target}/**");
    expect(config).not.toMatch(/ignore:[^\]]*onnxruntime\.dll/);
  });

  it("finds the library of this checkout (development and tests)", () => {
    const segments = onnxRuntimeLibrarySegments(process.platform, process.arch);
    if (!segments) return;
    const found = resolveOnnxRuntimeLibrary(path.join(__dirname, "..", "src", "utility"));
    expect(found).toBe(path.resolve(__dirname, "..", "node_modules", "onnxruntime-node", ...segments));
  });
});
