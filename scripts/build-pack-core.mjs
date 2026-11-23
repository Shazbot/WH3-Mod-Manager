import { existsSync } from "node:fs";
import fs from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const { nativeFileName } = createRequire(import.meta.url)("../native/whmm-node-pkg/platform.cjs");
const projectRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

await build({
  entryPoints: [path.join(projectRoot, "src/packCore/index.ts")],
  outfile: path.join(projectRoot, "tools/packCore/dist/index.cjs"),
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  sourcemap: true,
  external: ["@mongodb-js/zstd", "lz4-napi"],
});

// Loader looks for native/<file>.node next to the bundle.
const nativeSource = path.join(projectRoot, "native", "whmm-node-pkg");
const nativeDestination = path.join(projectRoot, "tools/packCore/dist/native");
await fs.mkdir(nativeDestination, { recursive: true });
const currentNative = nativeFileName();
for (const name of currentNative && existsSync(path.join(nativeSource, currentNative)) ? [currentNative] : []) {
  await fs.copyFile(path.join(nativeSource, name), path.join(nativeDestination, name));
}
