import { app } from "electron";
import * as fs from "node:fs";
import * as nodePath from "node:path";

const HOST_EXECUTABLE_NAME = "WH3AssetHost.exe";
const HOST_REPOSITORY_RELATIVE_PATH = nodePath.join("tools", "WH3AssetHost", HOST_EXECUTABLE_NAME);
const HOST_PROJECT_RELATIVE_PATH = nodePath.join("Tools", "WH3AssetHost");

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
