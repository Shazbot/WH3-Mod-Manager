// electron-forge's renderer config, until Electron is removed: the renderer config (`webpack.renderer.tauri.config.js`)
// with forge's entries and output, the native module loaders, and electron-log as the renderer logger.
const path = require("path");
const renderer = require("./webpack.renderer.tauri.config");
const plugins = require("./webpack.plugins");

const isProduction = process.argv[process.argv.indexOf("--mode") + 1] === "production";

// Native node modules. The TypeScript rule of the shared rules is already in the renderer config.
const nativeRules = require("./webpack.rules").filter((rule) => rule.use !== undefined && !rule.test.test("a.ts"));

module.exports = {
  module: {
    rules: [...nativeRules, ...renderer.module.rules],
  },
  plugins: plugins,
  devtool: isProduction ? "source-map" : "eval-cheap-module-source-map",
  cache: {
    type: "filesystem",
    buildDependencies: {
      config: [
        __filename,
        require.resolve("./webpack.renderer.tauri.config"),
        require.resolve("./webpack.rules"),
        require.resolve("./webpack.plugins"),
      ],
    },
  },
  resolve: {
    ...renderer.resolve,
    alias: {
      ...renderer.resolve.alias,
      [path.resolve(__dirname, "src/platform/tauriLog")]: "electron-log/renderer",
    },
  },
  optimization: renderer.optimization,
  output: {
    // Use renderer-specific naming to avoid conflicts
    chunkFilename: isProduction ? "renderer.[name].[contenthash].js" : "renderer.[name].js",
    filename: isProduction ? "renderer.[name].[contenthash].js" : "renderer.[name].js",
  },
  performance: renderer.performance,
};
