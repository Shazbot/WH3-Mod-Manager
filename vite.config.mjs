// The renderer build (docs/NATIVE.md, "Build and run"). `yarn build:renderer:tauri` writes
// dist-tauri/renderer/{main_window,viewer,skills,tech_trees}/index.html + js/ + assets/, and
// dist-tauri/renderer-inputs.json, the bundled files, for the third-party notices of the package.
// `yarn serve:renderer:tauri` (part of `yarn tauri:dev`) serves the same pages on Tauri's devUrl.
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

import { reactCompiler } from "./scripts/react-compiler-vite.mjs";

const { createBuildLogger } = createRequire(import.meta.url)("./scripts/react-compiler.cjs");

const projectRoot = fileURLToPath(new URL(".", import.meta.url));
const outDir = path.join(projectRoot, "dist-tauri", "renderer");

const PAGES = [
  { name: "main_window", entry: "/src/platform/entries/main.ts", html: "src/index.html" },
  { name: "viewer", entry: "/src/platform/entries/viewer.ts", html: "src/viewer/viewerIndex.html" },
  { name: "skills", entry: "/src/platform/entries/skills.ts", html: "src/viewer/viewerIndex.html" },
  { name: "tech_trees", entry: "/src/platform/entries/techTrees.ts", html: "src/viewer/viewerIndex.html" },
];

const pageId = (page) => path.join(projectRoot, page.name, "index.html").replaceAll("\\", "/");

/** The HTML template of a page with its entry's script tag added. */
const pageHtml = (page) =>
  fs
    .readFileSync(path.join(projectRoot, page.html), "utf8")
    .replace("</body>", `  <script type="module" src="${page.entry}"></script>\n  </body>`);

/**
 * Serves and builds `<name>/index.html` from the templates. The paths must keep `/main_window` and `/viewer` in them:
 * TopBar.tsx and appSlice.ts route on `window.location.pathname`.
 */
const pages = {
  name: "whmm-pages",
  enforce: "pre",
  resolveId(id) {
    const normalized = id.replaceAll("\\", "/");
    return PAGES.some((page) => pageId(page) === normalized) ? normalized : null;
  },
  load(id) {
    const page = PAGES.find((candidate) => pageId(candidate) === id);
    return page ? pageHtml(page) : null;
  },
  configureServer(server) {
    server.middlewares.use((request, response, next) => {
      const url = (request.url ?? "").split("?", 1)[0];
      const page = PAGES.find(({ name }) => url === `/${name}/index.html`);
      if (!page) return next();
      server
        .transformIndexHtml(url, pageHtml(page))
        .then((html) => response.setHeader("Content-Type", "text/html").end(html))
        .catch(next);
    });
  },
};

// package.json "sideEffects" lists only a few files, so the entries' bare imports of the shim and the renderer files
// would be dropped.
const sideEffectFiles = /\/src\/(platform\/.+|renderer(Main|Viewer|Skills|TechTrees))\.ts$/;
const entrySideEffects = {
  name: "whmm-entry-side-effects",
  transform: {
    filter: { id: sideEffectFiles },
    handler: () => ({ moduleSideEffects: true }),
  },
};

// What the main window loads at startup, 4.6 MiB with Vite. One dynamic import of a whole icon set once made it
// 29.4 MiB.
const MAX_STARTUP_BYTES = 6 * 1024 * 1024;

/** Fails the build when the main window loads too much at startup, and lists the bundled files for the notices. */
const buildReport = {
  name: "whmm-build-report",
  apply: "build",
  writeBundle(_options, bundle) {
    const entry = Object.values(bundle).find(
      (output) => output.type === "chunk" && output.isEntry && output.name === "main_window",
    );
    if (!entry) this.error("The build has no main_window entry");
    const files = new Set();
    const visit = (fileName) => {
      const chunk = bundle[fileName];
      if (files.has(fileName) || chunk?.type !== "chunk") return;
      files.add(fileName);
      for (const css of chunk.viteMetadata?.importedCss ?? []) files.add(css);
      for (const imported of chunk.imports) visit(imported);
    };
    visit(entry.fileName);
    const bytes = [...files].reduce((sum, file) => sum + fs.statSync(path.join(outDir, file)).size, 0);
    const mib = (value) => (value / 1024 / 1024).toFixed(2);
    const summary = `main_window loads ${mib(bytes)} MiB at startup`;
    if (bytes > MAX_STARTUP_BYTES) {
      this.error(`${summary}, the limit is ${mib(MAX_STARTUP_BYTES)} MiB: ${[...files].join(", ")}`);
    }
    console.log(`${summary} in ${files.size} files`);

    // The modules left after tree shaking. Styles and assets have no code in a chunk, so they come from the graph.
    const chunkModules = Object.values(bundle).flatMap((output) => (output.type === "chunk" ? output.moduleIds : []));
    const otherModules = [...this.getModuleIds()].filter((id) => !/\.([cm]?[jt]sx?)($|\?)/.test(id));
    const inputs = [...chunkModules, ...otherModules]
      .map((id) => id.split("?", 1)[0])
      .filter((id) => path.isAbsolute(id));
    // Beside the renderer folder, which is embedded in the exe as a whole.
    fs.writeFileSync(`${outDir}-inputs.json`, JSON.stringify([...new Set(inputs)].sort()));
  },
};

export default defineConfig({
  root: projectRoot,
  appType: "mpa",
  publicDir: false,
  cacheDir: ".cache/vite",
  plugins: [pages, entrySideEffects, reactCompiler({ logger: createBuildLogger() }), react(), buildReport],
  define: {
    "process.env.WHMM_VERBOSE_NODE_EDITOR": JSON.stringify(process.env.WHMM_VERBOSE_NODE_EDITOR ?? ""),
  },
  resolve: { alias: { "@": projectRoot.replace(/[\\/]$/, "") } },
  // Tauri's devUrl and the dev CSP name this port.
  server: { port: 3100, strictPort: true, host: "localhost", hmr: { overlay: false } },
  optimizeDeps: {
    entries: PAGES.map((page) => page.entry.slice(1)),
    // The React Compiler adds this import after Vite's scan, which would bundle the dependencies twice.
    include: ["react/compiler-runtime"],
  },
  build: {
    outDir,
    emptyOutDir: true,
    assetsInlineLimit: 0,
    reportCompressedSize: false,
    chunkSizeWarningLimit: 1024,
    rolldownOptions: {
      input: Object.fromEntries(PAGES.map((page) => [page.name, pageId(page)])),
      output: {
        // The shim must run before the renderer code, also when they end up in different chunks.
        strictExecutionOrder: true,
        entryFileNames: "js/[name].js",
        chunkFileNames: "js/[name]-[hash].js",
        assetFileNames: "assets/[name].[hash][extname]",
      },
    },
  },
});
