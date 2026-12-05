// Where the ONNX Runtime library that `onnxruntime-node` ships lives, for the Rust ONNX node (S7-5): it loads that one file
// (`ort` with `load-dynamic`), so no second copy of the runtime is bundled. No electron import: shared with the headless tools.
import * as fs from "node:fs";
import * as nodePath from "node:path";

/** `bin/napi-v6/<platform>/<arch>/<library>` inside the `onnxruntime-node` package. */
export const onnxRuntimeLibrarySegments = (platform: string, arch: string): string[] | undefined => {
  const library =
    platform === "win32"
      ? "onnxruntime.dll"
      : platform === "linux"
        ? "libonnxruntime.so.1"
        : platform === "darwin"
          ? "libonnxruntime.1.dylib"
          : undefined;
  return library ? ["bin", "napi-v6", platform, arch, library] : undefined;
};

/**
 * The places to look, from the directory of the running bundle:
 * - packaged and `electron-forge start`: `.webpack/main` next to `.webpack/node_modules` (the CopyPlugin of
 *   `webpack.main.config.js` copies `onnxruntime-node` to `../node_modules/onnxruntime-node` of the main output);
 * - the headless tools (`dist/cli`, `dist/mcp`) and tests (`src/utility`): the repository's `node_modules`.
 */
export const onnxRuntimeLibraryCandidates = (
  bundleDirectory: string,
  platform: string = process.platform,
  arch: string = process.arch,
): string[] => {
  const segments = onnxRuntimeLibrarySegments(platform, arch);
  if (!segments) return [];
  return [1, 2, 3].map((levels) =>
    nodePath.join(
      bundleDirectory,
      ...Array<string>(levels).fill(".."),
      "node_modules",
      "onnxruntime-node",
      ...segments,
    ),
  );
};

/** The first candidate that exists (absolute), or undefined. */
export const resolveOnnxRuntimeLibrary = (
  bundleDirectory: string,
  exists: (candidate: string) => boolean = fs.existsSync,
  platform: string = process.platform,
  arch: string = process.arch,
): string | undefined =>
  onnxRuntimeLibraryCandidates(bundleDirectory, platform, arch)
    .map((candidate) => nodePath.resolve(candidate))
    .find((candidate) => exists(candidate));
