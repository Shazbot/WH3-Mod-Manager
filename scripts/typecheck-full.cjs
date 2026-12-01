const { spawnSync } = require("node:child_process");
const path = require("node:path");

function typecheckFull() {
  const compilerDir = path.dirname(require.resolve("@typescript/native/package.json"));
  const result = spawnSync(
    process.execPath,
    [path.join(compilerDir, "bin", "tsc"), "--noEmit", "--incremental", "false"],
    {
      cwd: path.resolve(__dirname, ".."),
      stdio: "inherit",
    },
  );
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`Full TypeScript check failed (${result.signal ?? `exit ${result.status}`}).`);
  }
}

module.exports = typecheckFull;

if (require.main === module) typecheckFull();
