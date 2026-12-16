// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). The Unit Viewer asset
// adapter (S18-2): the details/prewarm resolution over the Rust `unit_viewer_assets_resolve` command. The
// `whmm://unit-asset` protocol read is the Rust asset resolver's (T3b). Free of Electron except `getMainBackend`.
import type { UnitViewerAssetsResolveArgs, UnitViewerAssetsResolveResult } from "./bindings";
import { getMainBackend } from "./main";

/**
 * The requested spellings that resolve in the session, without exact duplicates. `warm` also loads the bytes into the
 * session cache (prewarm). `expired` is true for a session the backend no longer holds.
 */
export const resolveUnitViewerAssetsNative = async (
  sessionId: string,
  paths: readonly string[],
  warm: boolean,
): Promise<UnitViewerAssetsResolveResult> => {
  const args: UnitViewerAssetsResolveArgs = { sessionId, paths: [...paths], warm };
  const text = await getMainBackend().command("unit_viewer_assets_resolve", JSON.stringify(args), null);
  return JSON.parse(text) as UnitViewerAssetsResolveResult;
};
