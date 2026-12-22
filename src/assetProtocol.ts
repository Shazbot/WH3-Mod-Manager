/**
 * Serves images and generated preview assets over a URL instead of handing the renderer the bytes.
 *
 * Every icon and unit card used to travel to the renderer base64 encoded and get rendered as a
 * `data:` URL. That costs three times over: the encoded string is a third larger than the file, it
 * is copied through IPC and held in renderer state for as long as the view lives, and a `data:` URL
 * is its own cache key, so the same icon drawn on forty nodes is forty strings and forty decodes.
 *
 * With a URL the renderer holds forty copies of a sixty character string, Chromium fetches each
 * distinct image once, and its image cache owns the decoded bitmaps and can evict them under
 * pressure - which JS strings in a Redux store can never do.
 */
import { net, protocol } from "electron";
import { pathToFileURL } from "url";
import { ASSET_SCHEME, type AssetBytes } from "./assetUrls";
import type { AppAssetServeResult, AppIconGeneration, AppIconsRegisterArgs } from "./backend/bindings";
import { getMainBackend } from "./backend/main";

export { ASSET_SCHEME, iconAssetUrl, modelPreviewAssetUrl, unitAssetUrl, type AssetBytes } from "./assetUrls";

/**
 * Registers icon bytes a feature has already read out of its packs for the `whmm://icon` host, which Rust serves.
 *
 * Shared by the skills and technology views (the Unit Viewer, Buildings and Ancillaries builds register inside Rust):
 * pack file paths are unique across the game, and a mod overriding an icon overrides it for all of them, so last write
 * wins. Returns the generation the URLs built afterwards carry.
 */
export const registerIconAssets = async (icons: Record<string, AssetBytes>): Promise<number> => {
  const entries = Object.entries(icons);
  const args: AppIconsRegisterArgs = {
    icons: entries.map(([path, asset]) => ({ path, mimeType: asset.mimeType })),
  };
  const reply = await getMainBackend().commandWithBuffers(
    "app_icons_register",
    JSON.stringify(args),
    entries.map(([, asset]) => asset.buffer),
    null,
  );
  return (JSON.parse(reply.json) as AppIconGeneration).generation;
};

/**
 * Must run before the app is ready, which is why it is not folded into the handler below.
 *
 * `standard` is what lets a relative-free absolute URL parse at all; `secure` keeps the page it is
 * used from being treated as mixed content; `supportFetchAPI` is there so a view can probe an asset
 * without an `<img>` if it ever needs to.
 */
export const registerAssetSchemeAsPrivileged = () => {
  protocol.registerSchemesAsPrivileged([
    {
      scheme: ASSET_SCHEME,
      privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true },
    },
  ]);
};

const notFound = () => new Response(undefined, { status: 404 });

/**
 * Answers a request Rust resolved (`app_asset_serve`): the bytes come back as the command's attachment, or, for a big
 * file (the campaign-map images are up to ~100 MB), as a path that is streamed from disk instead of read into memory.
 * The statuses, mime types and cache-control strings are Rust's; a 500 is logged there.
 */
const serveFromRust = async (url: string): Promise<Response> => {
  let backend: ReturnType<typeof getMainBackend>;
  try {
    backend = getMainBackend();
  } catch {
    // No addon (WHMM_NATIVE=off): no session, icon or thumbnail exists to be served, which is what every host answered.
    return notFound();
  }
  const reply = await backend.commandWithBuffers("app_asset_serve", JSON.stringify({ url }), [], null);
  const result = JSON.parse(reply.json) as AppAssetServeResult;
  if (result.status !== 200) return new Response(undefined, { status: result.status });
  const headers: Record<string, string> = {};
  if (result.mime) headers["content-type"] = result.mime;
  if (result.cacheControl) headers["cache-control"] = result.cacheControl;
  if (result.filePath) {
    try {
      const file = await net.fetch(pathToFileURL(result.filePath).toString());
      return file.ok && file.body ? new Response(file.body, { status: 200, headers }) : notFound();
    } catch {
      // Checked by Rust a moment ago, gone by the time it was read.
      return notFound();
    }
  }
  const body = reply.buffers[0];
  if (!body) return notFound();
  // A view over the backend's buffer rather than a copy: it was copied into V8 memory once, by the addon.
  return new Response(new Uint8Array(body.buffer as ArrayBuffer, body.byteOffset, body.byteLength), {
    status: 200,
    headers,
  });
};

/**
 * Rust resolves every host: registered icons, Unit Viewer and Visuals pack images, campaign-map images, mod thumbnails
 * and the files of asset host previews (`model-preview`).
 */
export const registerAssetProtocol = () => {
  protocol.handle(ASSET_SCHEME, async (request) => {
    try {
      return await serveFromRust(request.url);
    } catch (error) {
      console.error("Failed to serve asset:", request.url, error);
      return new Response(undefined, { status: 500 });
    }
  });
};
