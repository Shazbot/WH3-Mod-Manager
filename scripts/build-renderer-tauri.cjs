// Also writes dist-tauri/renderer-inputs.json, the bundled files, for the third-party notices of the package.
// Builds (or serves, with --serve) the Tauri renderer bundles: `yarn build:renderer:tauri`, `yarn tauri:dev`.
// Uses webpack's Node API (the repo has no webpack-cli); the dev server is webpack-dev-server.
const fs = require("fs");
const path = require("path");

/** The files of every module of a compilation and its children, concatenated modules included. */
function bundledFiles(compilation, files = new Set()) {
  const add = (module) => {
    if (module.modules) for (const inner of module.modules) add(inner);
    const resource = module.resource ?? module.rootModule?.resource;
    if (resource) files.add(resource.split("?")[0]);
  };
  for (const module of compilation.modules) add(module);
  for (const child of compilation.children) bundledFiles(child, files);
  return files;
}

// What the main window loads at startup, 4.2 MiB when the limit was set. One dynamic import of a whole icon set
// once made it 29.4 MiB.
const MAX_STARTUP_BYTES = 6 * 1024 * 1024;

/** Why the scripts and styles the main window loads at startup are too large, or null. */
function startupSizeError(compilation) {
  const files = compilation.entrypoints.get("main_window").getFiles();
  const bytes = files.reduce((sum, file) => sum + compilation.getAsset(file).source.size(), 0);
  if (bytes <= MAX_STARTUP_BYTES) return null;
  const mib = (value) => (value / 1024 / 1024).toFixed(2);
  return `main_window loads ${mib(bytes)} MiB at startup, the limit is ${mib(MAX_STARTUP_BYTES)} MiB: ${files.join(", ")}`;
}

const serve = process.argv.includes("--serve");
const mode = serve ? "development" : "production";
// The renderer config decides production from `--mode` in argv.
process.argv.push("--mode", mode);

const webpack = require("webpack");
const webpackConfig = require("../webpack.renderer.tauri.config");

if (serve) {
  const WebpackDevServer = require("webpack-dev-server");
  const compiler = webpack(webpackConfig);
  const server = new WebpackDevServer(webpackConfig.devServer, compiler);
  server.start().then(
    () => console.log(`Tauri renderer dev server on http://localhost:${webpackConfig.devServer.port}`),
    (error) => {
      console.error(error);
      process.exit(1);
    },
  );
} else {
  const started = Date.now();
  webpack(webpackConfig, (error, stats) => {
    if (error) {
      console.error(error);
      process.exit(1);
    }
    console.log(stats.toString({ colors: false, modules: false, children: false, chunks: false, assets: true }));
    if (stats.hasErrors()) process.exit(1);
    const tooLarge = startupSizeError(stats.compilation);
    if (tooLarge) {
      console.error(tooLarge);
      process.exit(1);
    }
    // Beside the renderer folder, which is embedded in the exe as a whole.
    fs.writeFileSync(
      path.join(webpackConfig.output.path, "..", "renderer-inputs.json"),
      JSON.stringify([...bundledFiles(stats.compilation)].sort()),
    );
    console.log(
      `Tauri renderer built in ${((Date.now() - started) / 1000).toFixed(1)} s -> ${path.relative(process.cwd(), webpackConfig.output.path)}`,
    );
  });
}
