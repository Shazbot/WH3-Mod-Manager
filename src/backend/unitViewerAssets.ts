// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). The Unit Viewer asset
// adapters (S18-2): the `whmm://unit-asset` protocol read and the details/prewarm resolution over the Rust
// `unit_viewer_asset` and `unit_viewer_assets_resolve` commands. Free of Electron except `getMainBackend`.
import type {
  UnitViewerAssetArgs,
  UnitViewerAssetResult,
  UnitViewerAssetsResolveArgs,
  UnitViewerAssetsResolveResult,
} from "./bindings";
import { getMainBackend } from "./main";

/**
 * One image of a Unit Viewer session as the protocol serves it (a DDS arrives as PNG), or undefined for a 404 (unknown
 * session, blank path, not found). The bytes are the backend's buffer, not copied. A failed command (for example an
 * undecodable DDS) is rethrown so the protocol answers 500.
 */
export const getUnitViewerAssetNative = async (
  sessionId: string,
  path: string,
): Promise<{ buffer: Buffer; mimeType: string } | undefined> => {
  const args: UnitViewerAssetArgs = { sessionId, path };
  const reply = await getMainBackend().commandWithBuffers("unit_viewer_asset", JSON.stringify(args), [], null);
  const result = JSON.parse(reply.json) as UnitViewerAssetResult;
  const body = reply.buffers[0];
  if (!result.found || !body) return undefined;
  // A view over the backend's buffer, not a copy: the protocol hands it to the Response as is.
  return {
    buffer: Buffer.from(body.buffer, body.byteOffset, body.byteLength),
    mimeType: result.mimeType || "image/png",
  };
};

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
