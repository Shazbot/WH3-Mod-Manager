/**
 * Renderer bundles (webpack target "web", no Node polyfills).
 * Cruise from the four renderer entries; boundary violations are never baselined.
 */
const { baseOptions } = require("./.dependency-cruiser.shared.cjs");

module.exports = {
  forbidden: [
    {
      name: "renderer-no-node-core",
      comment:
        "Node core modules are unavailable in the web target (webpack has no fallbacks for them). " +
        "depcruise normalises node:os to os, so the node: prefix cannot be told apart; all core modules are forbidden.",
      severity: "error",
      from: {},
      to: { dependencyTypes: ["core"] },
    },
  ],
  options: { ...baseOptions, tsPreCompilationDeps: false },
};
