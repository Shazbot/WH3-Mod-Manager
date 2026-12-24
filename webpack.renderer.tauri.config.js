// The renderer webpack config (docs/NATIVE.md "Tauri shell (T0)"). electron-forge's `webpack.renderer.config.js` is a
// wrapper that adds what only Electron needs.
// Output: dist-tauri/renderer/{main_window,viewer,skills,tech_trees}/index.html + js/ + assets/.
// The four HTML paths must keep `/main_window` and `/viewer` in them: TopBar.tsx and appSlice.ts route on
// `window.location.pathname`.
const fs = require("fs");
const path = require("path");

const plugins = require("./webpack.plugins");
const { createBuildLogger } = require("./scripts/react-compiler.cjs");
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
const rules = [
  // Keeps UMD packages on their CommonJS branch.
  { test: /\.m?js$/, parser: { amd: false } },
  {
    test: /\.ts$/,
    exclude: /(node_modules|\.webpack)/,
    use: { loader: "esbuild-loader", options: {} },
  },
  {
    // React Compiler (Babel) runs first, then esbuild strips TS/JSX.
    test: /\.tsx$/,
    exclude: /(node_modules|\.webpack)/,
    use: [
      { loader: "esbuild-loader", options: { jsx: "automatic" } },
      {
        loader: "babel-loader",
        options: {
          babelrc: false,
          configFile: false,
          cacheDirectory: true,
          plugins: [
            ["@babel/plugin-syntax-typescript", { isTSX: true }],
            // The logger warns when a component outside the allowlist is skipped (docs/REACT_COMPILER.md).
            ["babel-plugin-react-compiler", { target: "19", logger: createBuildLogger() }],
          ],
        },
      },
    ],
  },
  {
    test: /\.css$/,
    use: [{ loader: "style-loader" }, { loader: "css-loader" }, { loader: "postcss-loader" }],
  },
  {
    test: /\.(png|svg|jpg|jpeg|gif|ico)$/i,
    type: "asset/resource",
  },
  ...entryRules,
];

module.exports = {
  mode: isProduction ? "production" : "development",
  target: "web",
  // The bundles are embedded in the exe; source maps would double their size.
  devtool: isProduction ? false : "eval-cheap-module-source-map",
  entry: Object.fromEntries(PAGES.map((page) => [page.name, page.entry])),
  module: { rules },
  plugins: [
    new StaticHtmlPlugin(),
    // React Refresh only helps the dev server, and its runtime must not ship.
    ...(isProduction ? [] : plugins),
  ],
  // A one-off production build is not worth ~800 MB of disk cache; the dev server keeps its filesystem cache.
  cache: isProduction
    ? false
    : {
        type: "filesystem",
        name: "tauri-development",
        buildDependencies: { config: [__filename, require.resolve("./webpack.plugins")] },
      },
  resolve: {
    extensions: [".js", ".ts", ".jsx", ".tsx", ".css"],
    fallback: {
      http: require.resolve("stream-http"),
      os: require.resolve("os-browserify/browser"),
      https: require.resolve("https-browserify"),
      path: require.resolve("path-browserify"),
    },
    alias: {
      "@": path.resolve(__dirname, "./"),
    },
  },
  optimization: isProduction
    ? {
        splitChunks: {
          chunks: "all",
          maxInitialRequests: 20,
          maxAsyncRequests: 20,
          cacheGroups: {
            default: {
              minChunks: 2,
              priority: -20,
              reuseExistingChunk: true,
            },
            vendor: {
              test: /[\/]node_modules[\/]/,
              name: "renderer-vendors",
              // Keep dependencies that are only reachable from lazy feature tabs out of the
              // startup vendor chunk. Shared async dependencies can still be split by the other
              // groups/default async chunks when a feature is opened.
              chunks: "initial",
              priority: 10,
              enforce: true,
            },
            reactIcons: {
              test: /[\/]node_modules[\/]react-icons[\/]/,
              name: "renderer-react-icons",
              chunks: "async",
              priority: 15,
            },
            flowbite: {
              test: /[\/]src[\/]flowbite[\/]/,
              name: "renderer-flowbite",
              chunks: "async",
              priority: 8,
            },
            viewer: {
              test: /[\/]src[\/]components[\/]viewer[\/]/,
              name: "renderer-viewer",
              chunks: "async",
              priority: 12,
            },
            skillsViewer: {
              test: /[\/]src[\/]components[\/]skillsViewer[\/]/,
              name: "renderer-skills-viewer",
              chunks: "async",
              priority: 12,
            },
          },
        },
        // Enable tree shaking
        usedExports: true,
        sideEffects: true,
      }
    : {},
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
  // Performance optimizations
  performance: {
    hints: isProduction ? "warning" : false,
    maxEntrypointSize: 1024000, // 1MB
    maxAssetSize: 512000, // 512KB
  },
};
