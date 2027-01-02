import path from "node:path";
import { fileURLToPath } from "node:url";

import { defineConfig } from "vitest/config";

import { reactCompiler } from "./scripts/react-compiler-vite.mjs";

const projectRoot = fileURLToPath(new URL(".", import.meta.url));
const alias = {
  "@": path.resolve(projectRoot),
};

export default defineConfig({
  root: projectRoot,
  plugins: [reactCompiler()],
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
        plugins: [reactCompiler()],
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
        plugins: [reactCompiler()],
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
