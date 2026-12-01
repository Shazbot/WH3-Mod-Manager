import path from "node:path";
import { fileURLToPath } from "node:url";

import { transformSync } from "@babel/core";
import { defineConfig } from "vitest/config";

const projectRoot = fileURLToPath(new URL(".", import.meta.url));
// Matches the renderer build: React Compiler runs on src .tsx files only (webpack.renderer.config.js).
const reactCompilerFilePattern = /\/src\/.+\.tsx$/;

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

    const result = transformSync(source, {
      filename: filePath,
      babelrc: false,
      configFile: false,
      sourceMaps: true,
      plugins: [
        ["@babel/plugin-syntax-typescript", { isTSX: true }],
        ["babel-plugin-react-compiler", { target: "19" }],
      ],
    });
    return { code: result.code, map: result.map };
  },
};

export default defineConfig({
  root: projectRoot,
  plugins: [reactCompiler],
  resolve: {
    alias: {
      "@": path.resolve(projectRoot),
    },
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
        resolve: { alias: { "@": projectRoot } },
        test: {
          name: "node",
          include: ["test/**/*.node.test.ts"],
          environment: "node",
          setupFiles: ["./test/setup/node.ts"],
        },
      },
      {
        plugins: [reactCompiler],
        resolve: { alias: { "@": projectRoot } },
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
