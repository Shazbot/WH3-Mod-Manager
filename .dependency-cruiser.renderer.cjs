/**
 * Renderer bundles (webpack target "web", resolve.fallback only for path/os/http/https).
 * Cruise from the four renderer entries; boundary violations are never baselined.
 */
const { baseOptions } = require("./.dependency-cruiser.shared.cjs");

module.exports = {
  forbidden: [
    {
      name: "renderer-no-node-core",
      comment:
        "Node core modules are unavailable in the web target (webpack fallbacks exist only for path/os/http/https). " +
        "depcruise normalises node:os to os, so the node: prefix cannot be told apart; all core modules are forbidden.",
      severity: "error",
      from: {},
      to: { dependencyTypes: ["core"] },
    },
    {
      name: "renderer-no-electron",
      comment: "Windows must use the preload API, not electron directly.",
      severity: "error",
      from: {},
      to: { path: "^electron$" },
    },
    {
      name: "renderer-no-native",
      comment: "src/native loads a Node addon; it must never enter a renderer bundle.",
      severity: "error",
      from: {},
      to: { path: "^src/native/" },
    },
    {
      name: "renderer-no-main-backend",
      comment:
        "src/backend/main.ts (Electron main), src/backend/compatCheck.ts (the getCompatData handler), src/backend/globalSearch.ts (the runGlobalSearch handler), src/backend/visualsUnits.ts (the getVisualsUnitsData handler), src/backend/visualsSession.ts (the Visuals session handlers), src/backend/skills.ts (the skills handlers), src/backend/tech.ts (the technology handlers), src/backend/unitViewer.ts (the Unit Viewer handlers), src/backend/unitViewerAssets.ts (the Unit Viewer asset adapters), src/backend/ancillaries.ts (the Ancillaries handlers), src/backend/buildings.ts (the Buildings handlers), src/backend/esfMap.ts (the campaign map handlers), src/backend/cacheHandles.ts, src/backend/dbClone.ts (the executeDBDuplication adapter), and src/backend/generatedPack.ts are main-only.",
      severity: "error",
      from: {},
      to: {
        path: "^src/backend/(main|compatCheck|globalSearch|visualsUnits|visualsSession|skills|tech|unitViewer|unitViewerAssets|ancillaries|buildings|esfMap|cacheHandles|dbClone|generatedPack)\\.ts$",
      },
    },
  ],
  options: { ...baseOptions, tsPreCompilationDeps: false },
};
