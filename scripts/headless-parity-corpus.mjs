// Rebuilds test/fixtures/headlessParity/corpus from test/helpers/headlessParity/buildCorpus.ts.
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const output = path.resolve(process.argv[2] ?? path.join(root, "test/fixtures/headlessParity/corpus"));
const temporary = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-parity-corpus-"));
try {
  const bundle = path.join(temporary, "buildCorpus.cjs");
  await build({
    entryPoints: [path.join(root, "test/helpers/headlessParity/buildCorpus.ts")],
    outfile: bundle,
    bundle: true,
    platform: "node",
    format: "cjs",
    target: "node24",
    tsconfig: path.join(root, "tsconfig.tools.json"),
    logLevel: "warning",
  });
  const result = spawnSync(process.execPath, [bundle, output, root], { stdio: "inherit" });
  process.exitCode = result.status ?? 1;
} finally {
  fs.rmSync(temporary, { recursive: true, force: true });
}
