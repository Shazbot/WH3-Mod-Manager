// Standalone renderer build for the Tauri shell (docs/NATIVE.md "Tauri shell (T0)"). Reuses the Electron renderer
// config's rules/resolve/optimization; the Electron build (electron-forge) never loads this file.
// Output: dist-tauri/renderer/{main_window,viewer,skills,tech_trees}/index.html + js/ + assets/.
// The four HTML paths must keep `/main_window` and `/viewer` in them: TopBar.tsx and appSlice.ts route on
// `window.location.pathname`.
const fs = require("fs");
const path = require("path");

const webpack = require("webpack");
const base = require("./webpack.renderer.config");
const isProduction = process.argv[process.argv.indexOf("--mode") + 1] === "production";

const PAGES = [
  { name: "main_window", entry: "./src/platform/entries/main.ts", html: "./src/index.html" },
  { name: "viewer", entry: "./src/platform/entries/viewer.ts", html: "./src/viewer/viewerIndex.html" },
  { name: "skills", entry: "./src/platform/entries/skills.ts", html: "./src/viewer/viewerIndex.html" },
  { name: "tech_trees", entry: "./src/platform/entries/techTrees.ts", html: "./src/viewer/viewerIndex.html" },
];

/** Emits `<name>/index.html` from the Electron HTML templates with the entry's script tags added (no html-webpack-plugin). */
class StaticHtmlPlugin {
  apply(compiler) {
    const { Compilation, sources } = compiler.webpack;
    compiler.hooks.thisCompilation.tap("StaticHtmlPlugin", (compilation) => {
      compilation.hooks.processAssets.tap(
        { name: "StaticHtmlPlugin", stage: Compilation.PROCESS_ASSETS_STAGE_ADDITIONAL },
        () => {
          for (const page of PAGES) {
            const entrypoint = compilation.entrypoints.get(page.name);
            if (!entrypoint) continue;
            const scripts = entrypoint
              .getFiles()
              .filter((file) => file.endsWith(".js"))
              .map((file) => `    <script src="/${file}"></script>`)
              .join("\n");
            const template = fs.readFileSync(path.resolve(__dirname, page.html), "utf8");
            const html = template.replace("</body>", `${scripts}\n  </body>`);
            compilation.emitAsset(`${page.name}/index.html`, new sources.RawSource(html));
          }
        },
      );
    });
  }
}

// package.json "sideEffects" lists only a few files, so a bare `import "../tauriShim"` or `import "../../rendererMain"`
// in an entry would be pruned as side-effect free. Electron's entries are the renderer files themselves; ours wrap them.
const entryRules = [
  { test: /src[\\/]platform[\\/]/, sideEffects: true },
  { test: /src[\\/]renderer(Main|Viewer|Skills|TechTrees)\.ts$/, sideEffects: true },
];
const rules = [...base.module.rules, ...entryRules];

module.exports = {
  ...base,
  mode: isProduction ? "production" : "development",
  target: "web",
  // The bundles are embedded in the exe; source maps would double their size.
  devtool: isProduction ? false : base.devtool,
  entry: Object.fromEntries(PAGES.map((page) => [page.name, page.entry])),
  module: { rules },
  plugins: [
    new StaticHtmlPlugin(),
    // The asset relocator loader (shared rules) appends `__webpack_require__.ab = __dirname + "/native_modules"` to every
    // runtime. Electron's renderer has `__dirname`; a browser page does not, and the first statement would throw before
    // any entry code ran. An empty base makes it `/native_modules/`, where this build emits those assets.
    new webpack.BannerPlugin({ banner: 'var __dirname = "";', raw: true, entryOnly: true }),
    // React Refresh only helps the dev server, and its runtime must not ship.
    ...(isProduction ? [] : base.plugins),
  ],
  // A one-off production build is not worth ~800 MB of disk cache; the dev server keeps its filesystem cache.
  cache: isProduction
    ? false
    : {
        ...base.cache,
        name: "tauri-development",
        buildDependencies: { config: [__filename, ...base.cache.buildDependencies.config] },
      },
  resolve: {
    ...base.resolve,
    alias: {
      ...base.resolve.alias,
      // electron-log/renderer needs the Electron preload; the Tauri bundles log through the `renderer_log` command.
      "electron-log/renderer$": path.resolve(__dirname, "src/platform/tauriLog.ts"),
    },
  },
  output: {
    path: path.resolve(__dirname, "dist-tauri", "renderer"),
    publicPath: "/",
    clean: true,
    filename: "js/[name].js",
    chunkFilename: "js/[name].js",
    assetModuleFilename: "assets/[name].[hash:8][ext]",
  },
  devServer: {
    port: 3100,
    host: "localhost",
    hot: true,
    client: { overlay: false },
    devMiddleware: { writeToDisk: false },
  },
};
