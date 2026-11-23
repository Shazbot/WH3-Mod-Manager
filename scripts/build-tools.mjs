import { existsSync } from "node:fs";
import fs from "node:fs/promises";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build, context } from "esbuild";

const { nativeFileName } = createRequire(import.meta.url)("../native/whmm-node-pkg/platform.cjs");
const projectRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outputDirectory = path.join(projectRoot, "dist");
const buildOptions = {
  entryPoints: {
    "cli/main": path.join(projectRoot, "src/cli/main.ts"),
    "mcp/server": path.join(projectRoot, "src/mcp/server.ts"),
  },
  outdir: outputDirectory,
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  tsconfig: path.join(projectRoot, "tsconfig.tools.json"),
  packages: "external",
  sourcemap: true,
  external: ["@mongodb-js/zstd", "lz4-napi", "@modelcontextprotocol/*"],
};

const copySchemas = async () => {
  const schemaDirectory = path.join(outputDirectory, "schema");
  await fs.mkdir(schemaDirectory, { recursive: true });
  const schema = await fs.readFile(path.join(projectRoot, "schema/schema_wh3.json.zst"));
  await fs.writeFile(path.join(schemaDirectory, "schema_wh3.json.zst"), schema);
};

const copyNative = async () => {
  const nativeDirectory = path.join(projectRoot, "native", "whmm-node-pkg");
  const current = nativeFileName();
  const files = current && existsSync(path.join(nativeDirectory, current)) ? [current] : []; // current platform only
  // Next to each bundle (dist/cli/native, dist/mcp/native); the loader also checks dist/native.
  for (const target of ["native", "cli/native", "mcp/native"]) {
    await fs.mkdir(path.join(outputDirectory, target), { recursive: true });
    for (const name of files) await fs.copyFile(path.join(nativeDirectory, name), path.join(outputDirectory, target, name));
  }
};

if (process.argv.includes("--watch")) {
  const buildContext = await context(buildOptions);
  await buildContext.watch();
  await copySchemas();
  await copyNative();
} else {
  await build(buildOptions);
  await copySchemas();
  await copyNative();
}
