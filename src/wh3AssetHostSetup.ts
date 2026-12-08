import { app } from "electron";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import appData from "./appData";
import type { Wh3AssetHostMod } from "./wh3AssetHostPacks";

const HOST_EXECUTABLE_NAME = "WH3AssetHost.exe";
const HOST_REPOSITORY_RELATIVE_PATH = nodePath.join("tools", "WH3AssetHost", HOST_EXECUTABLE_NAME);
const HOST_PROJECT_RELATIVE_PATH = nodePath.join("Tools", "WH3AssetHost");

export const sanitizeEnabledMods = (value: unknown): Wh3AssetHostMod[] => {
  if (!Array.isArray(value)) return [];
  return value.flatMap((entry) => {
    if (!entry || typeof entry !== "object") return [];
    const candidate = entry as Partial<Wh3AssetHostMod>;
    if (typeof candidate.name !== "string" || typeof candidate.path !== "string") return [];
    const loadOrder = candidate.loadOrder;
    if (loadOrder != null && (!Number.isInteger(loadOrder) || loadOrder < 0)) return [];
    return [{ name: candidate.name, path: candidate.path, loadOrder }];
  });
};

export const normalizeVisualsModelAssetPath = (assetPath: string) => {
  if (process.platform !== "win32") {
    return { success: false as const, error: "The WH3 model preview host currently requires Windows." };
  }
  if (appData.currentGame !== "wh3") {
    return { success: false as const, error: "3D model previews currently support Total War: WARHAMMER III only." };
  }
  const normalizedAssetPath = assetPath?.trim();
  if (!normalizedAssetPath) return { success: false as const, error: "No model asset path was provided." };
  return { success: true as const, assetPath: normalizedAssetPath };
};

const getDevelopmentHostCandidates = (): string[] => {
  const assetEditorRoot = nodePath.resolve(app.getAppPath(), "..", "assedFork");
  return [
    nodePath.resolve(app.getAppPath(), HOST_REPOSITORY_RELATIVE_PATH),
    nodePath.join(assetEditorRoot, HOST_PROJECT_RELATIVE_PATH, "bin", "Debug", "net10.0-windows", HOST_EXECUTABLE_NAME),
    nodePath.join(assetEditorRoot, HOST_PROJECT_RELATIVE_PATH, "bin", "Release", "net10.0-windows", HOST_EXECUTABLE_NAME),
    nodePath.join(assetEditorRoot, HOST_PROJECT_RELATIVE_PATH, "bin", "Release", "net10.0-windows", "win-x64", HOST_EXECUTABLE_NAME),
    nodePath.join(assetEditorRoot, HOST_PROJECT_RELATIVE_PATH, "bin", "Release", "net10.0-windows", "win-x64", "publish", HOST_EXECUTABLE_NAME),
  ];
};

/** Packaged builds use their bundled host; development checks the override and existing sibling/repository paths. */
export const resolveWh3AssetHostExecutablePath = (): string => {
  const bundledPath = nodePath.join(process.resourcesPath, "WH3AssetHost", HOST_EXECUTABLE_NAME);
  const configuredPath = process.env.WH3_ASSET_HOST_PATH?.trim();
  const candidates = app.isPackaged
    ? [bundledPath]
    : [configuredPath, ...getDevelopmentHostCandidates()].filter((candidate): candidate is string => !!candidate);
  const executablePath = candidates.find((candidate) => fs.existsSync(candidate));
  if (executablePath) return executablePath;
  if (app.isPackaged) throw new Error(`Bundled WH3AssetHost.exe was not found at '${bundledPath}'.`);
  throw new Error([
    "WH3AssetHost.exe was not found.",
    "Provide tools/WH3AssetHost/WH3AssetHost.exe or set WH3_ASSET_HOST_PATH.",
    candidates.length > 0 ? `Checked: ${candidates.join(" | ")}` : "No executable candidates were available.",
  ].join(" "));
};
