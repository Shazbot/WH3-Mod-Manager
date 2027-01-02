/**
 * Renderer bundles (they run in a webview, without Node polyfills).
 * Cruise from the four renderer entries; boundary violations are never baselined.
 */
const { baseOptions } = require("./.dependency-cruiser.shared.cjs");

module.exports = {
  forbidden: [
    {
      name: "renderer-no-node-core",
      comment:
        "Node core modules are unavailable in the webview. " +
        "depcruise normalises node:os to os, so the node: prefix cannot be told apart; all core modules are forbidden.",
      severity: "error",
      from: {},
      to: { dependencyTypes: ["core"] },
    },
  ],
  options: { ...baseOptions, tsPreCompilationDeps: false },
};
