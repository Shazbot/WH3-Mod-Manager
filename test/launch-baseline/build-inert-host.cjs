const fs = require("node:fs");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const output = process.argv[2];
if (!output || !path.isAbsolute(output)) {
  console.error("Usage: node test/launch-baseline/build-inert-host.cjs <absolute-scratch-output-dir>");
  process.exit(2);
}
if (fs.existsSync(output) && fs.readdirSync(output).length) {
  console.error(`Refusing non-empty output directory: ${output}`);
  process.exit(2);
}
fs.mkdirSync(output, { recursive: true });
const project = path.join(__dirname, "inert-host", "InertHost.csproj");
const intermediates = fs.mkdtempSync(path.join(path.dirname(output), ".whmm-inert-build-"));
const obj = path.join(intermediates, "obj");
const bin = path.join(intermediates, "bin");
const dotnet = process.platform === "win32" ? "dotnet.exe" : "dotnet";
const result = spawnSync(dotnet, [
  "publish", project, "--configuration", "Release", "--runtime", "win-x64",
  "--self-contained", "true", "-p:PublishSingleFile=true",
  `-p:BaseIntermediateOutputPath=${obj}/`,
  `-p:MSBuildProjectExtensionsPath=${obj}/`,
  `-p:BaseOutputPath=${bin}/`,
  "--output", output,
], { stdio: "inherit" });
if (result.error) throw result.error;
process.exit(result.status ?? 1);
