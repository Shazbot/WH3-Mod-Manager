import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { transformSync } from "@babel/core";
import { defineConfig } from "vitest/config";

const projectRoot = fileURLToPath(new URL(".", import.meta.url));
// Matches the renderer build: React Compiler runs on src .tsx files only (webpack.renderer.tauri.config.js).
const reactCompilerFilePattern = /\/src\/.+\.tsx$/;

const cacheDir = path.join(projectRoot, ".cache", "vitest-react-compiler");
const require = createRequire(import.meta.url);
const alias = {
  "@": path.resolve(projectRoot),
  // The TypeScript pack code still imports "electron"; the tests mock it (plan 26, step 5 removes both).
  electron: path.resolve(projectRoot, "src/types/electronStub.ts"),
};

// Everything except `filename`; shared by the transform and the cache key so they cannot drift.
const babelOptions = {
  babelrc: false,
  configFile: false,
  sourceMaps: true,
  plugins: [
    ["@babel/plugin-syntax-typescript", { isTSX: true }],
    ["babel-plugin-react-compiler", { target: "19" }],
  ],
};

const sha256 = (value) => createHash("sha256").update(value).digest("hex");

let toolVersions;
const getToolVersions = () =>
  (toolVersions ??= ["@babel/core", "@babel/plugin-syntax-typescript", "babel-plugin-react-compiler"].map(
    (name) => require(`${name}/package.json`).version,
  ));

// Babel plus the compiler is slow on every run, so the result is cached on disk: one entry per source file, in
// `.cache/vitest-react-compiler/`, overwritten on edit. The key covers the path, source, Babel options, tool versions
// and NODE_ENV/BABEL_ENV. Any cache read or write problem is a miss; Babel errors are never cached.
const readCache = (cacheFile, key) => {
  try {
    const entry = JSON.parse(fs.readFileSync(cacheFile, "utf8"));
    return entry && entry.key === key && typeof entry.code === "string" ? entry : null;
  } catch {
    return null;
  }
};

const writeCache = (cacheFile, entry) => {
  const tempFile = `${cacheFile}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`;
  try {
    fs.mkdirSync(cacheDir, { recursive: true });
    fs.writeFileSync(tempFile, JSON.stringify(entry));
    fs.renameSync(tempFile, cacheFile);
  } catch {
    try {
      fs.rmSync(tempFile, { force: true });
    } catch {
      // Best effort.
    }
  }
};

// Tests run the same compiled components the app ships, so a component the compiler breaks fails here too. Like the
// renderer build it compiles the TSX source before TS and JSX are transformed (here by Vite's built-in Oxc): once JSX
// becomes function calls, the compiler reads `ref` props as refs passed to a function and skips the component. Vite
// chains this plugin's source map with the Oxc one, so stack traces still point at the source.
const reactCompiler = {
  name: "react-compiler",
  enforce: "pre",
  transform(source, id) {
    const filePath = id.split("?", 1)[0];
    if (filePath.includes("/node_modules/") || !reactCompilerFilePattern.test(filePath)) return null;

    const cacheFile = path.join(cacheDir, `${sha256(filePath)}.json`);
    const key = sha256(
      JSON.stringify([filePath, source, babelOptions, getToolVersions(), process.env.NODE_ENV, process.env.BABEL_ENV]),
    );
    const cached = readCache(cacheFile, key);
    if (cached) return { code: cached.code, map: cached.map };

    const result = transformSync(source, { ...babelOptions, filename: filePath });
    writeCache(cacheFile, { key, code: result.code, map: result.map });
    return { code: result.code, map: result.map };
  },
};

export default defineConfig({
  root: projectRoot,
  plugins: [reactCompiler],
  resolve: {
    alias,
  },
  test: {
    globals: true,
    coverage: {
      provider: "v8",
      reporter: ["text", "html", "lcov"],
      reportsDirectory: "./coverage",
    },
    projects: [
      {
        plugins: [reactCompiler],
        // Projects do not inherit the root `resolve`, and src code imports through the "@" alias.
        resolve: { alias },
        test: {
          name: "node",
          include: ["test/**/*.node.test.ts"],
          environment: "node",
          setupFiles: ["./test/setup/node.ts"],
        },
      },
      {
        plugins: [reactCompiler],
        resolve: { alias },
        test: {
          name: "dom",
          include: ["test/**/*.dom.test.ts", "test/**/*.dom.test.tsx"],
          environment: "jsdom",
          setupFiles: ["./test/setup/node.ts", "./test/setup/dom.ts"],
        },
      },
    ],
  },
});
