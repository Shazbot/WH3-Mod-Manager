/* eslint-disable @typescript-eslint/no-var-requires */
const CopyPlugin = require("copy-webpack-plugin");
const webpack = require("webpack");
const path = require("path");
const { nativeFileName } = require("./native/whmm-node-pkg/platform.cjs");
const relocateLoader = require("@vercel/webpack-asset-relocator-loader");
const AssetRelocatorPatch = require("@electron-forge/plugin-webpack/dist/util/AssetRelocatorPatch");

const isProduction = process.argv[process.argv.indexOf("--mode") + 1] === "production";
const isVerbose = process.env.WEBPACK_VERBOSE === "1";

/** CopyPlugin writes files without their mode; the Linux Steam sidecar must stay executable. */
const markSteamSidecarExecutable = () => ({
  apply(compiler) {
    compiler.hooks.afterEmit.tap("mark-steam-sidecar-executable", (compilation) => {
      const sidecar = path.resolve(compilation.outputOptions.path, "../steamworks/dist/linux64/whmm-steam");
      try {
        require("fs").chmodSync(sidecar, 0o755);
      } catch (error) {
        if (error.code !== "ENOENT") console.warn(`Could not mark ${sidecar} executable: ${error.code}`);
      }
    });
  },
});

/**
 * Dev only: restart Electron after the watched main bundle rebuilds. Forge already recompiles main in
 * watch mode but only relaunches when "rs" is typed; this webpack compiler runs in forge's process, so
 * emitting "rs" on stdin reuses forge's own restart path. Disable with WHMM_NO_MAIN_RESTART=1.
 */
const restartElectronOnRebuild = () => ({
  apply(compiler) {
    let isFirstBuild = true;
    let timer;
    compiler.hooks.done.tap("RestartElectronOnRebuild", (stats) => {
      if (isFirstBuild) {
        isFirstBuild = false;
        return;
      }
      if (stats.hasErrors()) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        console.info("[main] backend rebuilt, restarting Electron");
        process.stdin.emit("data", "rs");
      }, 300);
    });
  },
});

module.exports = {
  infrastructureLogging: {
    level: isVerbose ? "verbose" : "warn",
  },
  stats: isVerbose ? "verbose" : "errors-warnings",
  /**
   * These are the main-process entry points for the application. The asset-host IPC module is a
   * side-effect entry that registers its narrowly scoped handlers before the window can request a
   * preview; index.ts remains the normal application bootstrap.
   */
  entry: {
    index: ["./src/wh3AssetHostIpc.ts", "./src/index.ts"],
    // Forked by src/mixerStartpos/index.ts; bundled so the native @napi-rs/lzma goes through the asset relocator.
    mixerStartposWorker: "./src/mixerStartpos/worker.ts",
    // Forked by src/esfMap/campaignSave.ts to read campaign saves for the map panel's Import.
    campaignSaveWorker: "./src/esfMap/campaignSaveWorker.ts",
    // Forked by src/esfMap/campaignSave.ts to write an edited copy of a save from the map panel's Export to save.
    campaignSaveWriteWorker: "./src/esfMap/campaignSaveWriteWorker.ts",
  },
  // Put your normal webpack config below here
  module: {
    rules: require("./webpack.rules"),
  },
  resolve: {
    extensions: [".js", ".ts", ".jsx", ".tsx", ".css", ".json"],
    alias: {
      // "@": path.resolve(__dirname, "./"),
    },
  },
  optimization: {
    // Simpler optimization for main process
    splitChunks: {
      chunks: "async", // Only split async chunks to avoid conflicts
      cacheGroups: {
        default: false, // Disable default cache group
        vendors: false, // Disable vendor cache group
      },
    },
    // Enable tree shaking
    usedExports: true,
    sideEffects: true,
  },
  externals: {
    // Preserve ORT's platform-relative native binding and shared-library lookup.
    "onnxruntime-node": "commonjs2 onnxruntime-node",
    // Externalize large schema files to load them dynamically
    "../schema/schema_wh3.json": "commonjs2 ../schema/schema_wh3.json",
    "../schema/schema_wh2.json": "commonjs2 ../schema/schema_wh2.json",
    "../schema/schema_3k.json": "commonjs2 ../schema/schema_3k.json",
    "../schema/schema_att.json": "commonjs2 ../schema/schema_att.json",
    "../schema/schema_troy.json": "commonjs2 ../schema/schema_troy.json",
    "../schema/schema_ph.json": "commonjs2 ../schema/schema_ph.json",
    "../schema/schema_ph_dyn.json": "commonjs2 ../schema/schema_ph_dyn.json",
    "../schema/schema_wh3.json.zst": "../schema/schema_wh3.json.zst",
    "../schema/schema_wh2.json.zst": "../schema/schema_wh2.json.zst",
    "../schema/schema_3k.json.zst": "../schema/schema_3k.json.zst",
    "../schema/schema_att.json.zst": "../schema/schema_att.json.zst",
    "../schema/schema_troy.json.zst": "../schema/schema_troy.json.zst",
    "../schema/schema_ph.json.zst": "../schema/schema_ph.json.zst",
    "../schema/schema_ph_dyn.json.zst": "../schema/schema_ph_dyn.json.zst",
  },
  plugins: [
    new webpack.IgnorePlugin({ resourceRegExp: /^@aws-sdk\/client-s3$/ }),
    new CopyPlugin({
      patterns: [
        { from: "./temp/sub.js", to: "sub.js" },
        { from: "./temp/steamWorkerMode.js", to: "steamWorkerMode.js" },
        // The Steam sidecar of the host platform, beside its Steam API library (`resolveSteamWorkerPaths`).
        process.platform === "linux"
          ? {
              from: "./native/whmm-steam-pkg/whmm-steam",
              to: "../steamworks/dist/linux64/whmm-steam",
              noErrorOnMissing: true,
            }
          : {
              from: "./native/whmm-steam-pkg/whmm-steam.exe",
              to: "../steamworks/dist/win64/whmm-steam.exe",
              noErrorOnMissing: true,
            },
        { from: "./locales/**/*" },
        { from: "./steamworks/**/*", to: "../" },
        { from: "./schema/**/*", to: "../schema/[name][ext]" },
        {
          from: "./scripts/out/vanilla-pack-compression-by-extension.csv",
          to: "../scripts/out/vanilla-pack-compression-by-extension.csv",
        },
        { from: `./native/whmm-node-pkg/${nativeFileName()}`, to: "native/[name][ext]" },
        { from: "./node_modules/binary-file", to: "../node_modules/binary-file" },
        { from: "./node_modules/denodeify", to: "../node_modules/denodeify" },
        {
          from: "./node_modules/onnxruntime-node",
          to: "../node_modules/onnxruntime-node",
          globOptions: {
            ignore: [
              "**/script/**",
              "**/lib/**",
              "**/test/**",
              // Only ship the native binaries for the platform/arch being packaged (~85MB saved).
              ...["win32", "linux", "darwin"]
                .flatMap((platform) => ["x64", "arm64"].map((arch) => `${platform}/${arch}`))
                .filter((target) => target !== `${process.platform}/${process.arch}`)
                .map((target) => `**/bin/napi-v6/${target}/**`),
            ],
          },
        },
        { from: "./node_modules/onnxruntime-common", to: "../node_modules/onnxruntime-common" },
      ],
    }),
    {
      apply(compiler) {
        compiler.hooks.compilation.tap("webpack-asset-relocator-loader", (compilation) => {
          relocateLoader.initAssetCache(compilation, "native_modules");
        });
      },
    },
    ...(process.platform === "linux" ? [markSteamSidecarExecutable()] : []),
    ...(isProduction || process.env.WHMM_NO_MAIN_RESTART === "1" ? [] : [restartElectronOnRebuild()]),
  ],
  output: {
    pathinfo: false,
    // Use unique chunk naming to avoid conflicts
    chunkFilename: isProduction ? "main.[name].[contenthash].js" : "main.[name].js",
    filename: "[name].js", // index.js for the app, mixerStartposWorker.js / campaignSaveWorker.js for the workers
    // Clean output directory
    clean: isProduction,
  },
  devServer: {
    devMiddleware: {
      writeToDisk: true,
    },
    hot: true,
  },
  devtool: isProduction ? "source-map" : "inline-source-map",
  cache: {
    type: "filesystem",
    // Improve cache invalidation
    buildDependencies: {
      config: [__filename],
    },
  },
  // Performance optimizations
  performance: {
    hints: isProduction ? "warning" : false,
    maxEntrypointSize: 512000,
    maxAssetSize: 512000,
  },
};
