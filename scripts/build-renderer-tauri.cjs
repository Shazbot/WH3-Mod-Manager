// Builds (or serves, with --serve) the Tauri renderer bundles: `yarn build:renderer:tauri`, `yarn tauri:dev`.
// Uses webpack's Node API (the repo has no webpack-cli); the dev server is the one electron-forge already installs.
const path = require("path");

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
    console.log(
      `Tauri renderer built in ${((Date.now() - started) / 1000).toFixed(1)} s -> ${path.relative(process.cwd(), webpackConfig.output.path)}`,
    );
  });
}
