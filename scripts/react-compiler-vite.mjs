// The React Compiler as a Vite plugin, for the tests (vitest.config.mjs) and the Vite renderer build (vite.config.mjs).
import { createHash, randomBytes } from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { transformSync } from "@babel/core";

const projectRoot = fileURLToPath(new URL("..", import.meta.url));
// React Compiler runs on src .tsx files only.
const reactCompilerFilePattern = /\/src\/.+\.tsx$/;

const cacheDir = path.join(projectRoot, ".cache", "react-compiler");
const require = createRequire(import.meta.url);

// Everything except `filename` and `logger`; shared by the transform and the cache key so they cannot drift.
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
// `.cache/react-compiler/`, overwritten on edit. The key covers the path, source, Babel options, tool versions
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

// Tests run the same compiled components the app ships, so a component the compiler breaks fails here too. It
// compiles the TSX source before TS and JSX are transformed (by Vite's built-in Oxc): once JSX
// becomes function calls, the compiler reads `ref` props as refs passed to a function and skips the component. Vite
// chains this plugin's source map with the Oxc one, so stack traces still point at the source.
// `logger` (createBuildLogger in react-compiler.cjs) only sees files that are not in the cache.
export const reactCompiler = ({ logger } = {}) => ({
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

    const [syntax, [compiler, compilerOptions]] = babelOptions.plugins;
    const result = transformSync(source, {
      ...babelOptions,
      plugins: [syntax, [compiler, { ...compilerOptions, logger }]],
      filename: filePath,
    });
    writeCache(cacheFile, { key, code: result.code, map: result.map });
    return { code: result.code, map: result.map };
  },
});
