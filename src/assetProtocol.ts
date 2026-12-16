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
import * as fs from "fs";
import * as nodePath from "path";
import { pathToFileURL } from "url";
import { ASSET_SCHEME, MODEL_PREVIEW_HOST, type AssetBytes } from "./assetUrls";
import type { AppAssetServeResult, AppIconGeneration, AppIconsRegisterArgs, AppNoArgs } from "./backend/bindings";
import { createMainCommands, getMainBackend } from "./backend/main";

export { ASSET_SCHEME, iconAssetUrl, modelPreviewAssetUrl, unitAssetUrl, type AssetBytes } from "./assetUrls";

/**
 * Isolated output directories produced by WH3AssetHost. A generated GLB may reference sidecar
 * textures/buffers, so the protocol exposes files beneath this one registered directory rather than
 * only the primary GLB. The handler still never accepts an arbitrary filesystem root from a URL.
 */
const modelPreviewRoots = new Map<string, string>();
let nativeModelPreviewReader: ((previewId: string, segments: string[]) => Promise<Response>) | undefined;

/** Native preview files are read through the Rust manager's registered preview root. */
export const setNativeModelPreviewReader = (
  reader: ((previewId: string, segments: string[]) => Promise<Response>) | undefined,
) => {
  nativeModelPreviewReader = reader;
};

export type ModelPreviewServeTiming = {
  requestCount: number;
  bytesRead: number;
  fileReadMs: number;
  firstRequestStartMs?: number;
  lastResponseReadyMs?: number;
};

const modelPreviewServeTimings = new Map<string, ModelPreviewServeTiming>();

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

/** For tests and for a game switch, where every icon registered belongs to the previous game. */
export const clearIconAssets = async (): Promise<void> => {
  const args: AppNoArgs = {};
  await createMainCommands().appIconsClear(args);
};

/** Only directories created for host exports are registered; arbitrary filesystem roots are never URL-addressable. */
export const registerModelPreviewFile = (previewId: string, primaryFilePath: string) => {
  modelPreviewRoots.set(previewId, nodePath.dirname(primaryFilePath));
  modelPreviewServeTimings.set(previewId, {
    requestCount: 0,
    bytesRead: 0,
    fileReadMs: 0,
  });
};

export const getModelPreviewServeTiming = (previewId: string): ModelPreviewServeTiming | undefined => {
  const timing = modelPreviewServeTimings.get(previewId);
  return timing ? { ...timing } : undefined;
};

export const revokeModelPreviewFile = (previewId: string) => {
  modelPreviewRoots.delete(previewId);
  modelPreviewServeTimings.delete(previewId);
};

export const clearModelPreviewFiles = () => {
  modelPreviewRoots.clear();
  modelPreviewServeTimings.clear();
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

/** The URL identifies the bytes, so what it addresses can never change under it. */
const IMMUTABLE_CACHE_CONTROL = "public, max-age=31536000, immutable";

const MODEL_PREVIEW_MIME_TYPES: Record<string, string> = {
  ".glb": "model/gltf-binary",
  ".gltf": "model/gltf+json",
  ".bin": "application/octet-stream",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".ktx2": "image/ktx2",
  ".dds": "image/vnd-ms.dds",
};

const respondWith = (asset: AssetBytes, cacheControl = IMMUTABLE_CACHE_CONTROL) => {
  // A view over the buffer rather than a copy of it: the bytes are already in memory, and copying
  // them per request would undo the point of not encoding them in the first place. A buffer read out
  // of a pack can be a view into a pooled allocation, so the offset and length have to come along;
  // the assertion rules out the SharedArrayBuffer case, which a pack read cannot produce and which
  // `Response` will not take.
  const body = new Uint8Array(asset.buffer.buffer as ArrayBuffer, asset.buffer.byteOffset, asset.buffer.byteLength);
  return new Response(body, {
    status: 200,
    headers: {
      "content-type": asset.mimeType,
      // Icon URLs carry a generation and unit asset URLs a session id, both of which change when the
      // underlying packs do; a thumbnail has no such buster and passes a shorter lifetime instead.
      "cache-control": cacheControl,
    },
  });
};

const resolvePreviewFile = (root: string, relativeSegments: string[]): string | undefined => {
  if (
    relativeSegments.length === 0 ||
    relativeSegments.some((segment) => !segment || segment === "." || segment === "..")
  ) {
    return undefined;
  }

  const candidate = nodePath.resolve(root, ...relativeSegments);
  const relative = nodePath.relative(root, candidate);
  if (!relative || relative.startsWith("..") || nodePath.isAbsolute(relative)) return undefined;
  return candidate;
};

/**
 * GLB payloads stay on disk rather than being copied through Electron IPC. Relative files requested
 * by GLTFLoader are allowed only beneath the random preview directory registered after a successful
 * host export, so `..` or absolute-path URL tricks cannot escape into the filesystem.
 */
const serveModelPreview = async (previewId: string, relativeSegments: string[]) => {
  if (nativeModelPreviewReader) return nativeModelPreviewReader(previewId, relativeSegments);
  const root = modelPreviewRoots.get(previewId);
  if (!root) return notFound();
  const filePath = resolvePreviewFile(root, relativeSegments);
  if (!filePath) return notFound();
  const mimeType = MODEL_PREVIEW_MIME_TYPES[nodePath.extname(filePath).toLowerCase()] || "application/octet-stream";
  const requestStart = performance.now();
  try {
    const buffer = await fs.promises.readFile(filePath);
    const responseReady = performance.now();
    const timing = modelPreviewServeTimings.get(previewId);
    if (timing) {
      timing.requestCount += 1;
      timing.bytesRead += buffer.byteLength;
      timing.fileReadMs += responseReady - requestStart;
      timing.firstRequestStartMs ??= requestStart;
      timing.lastResponseReadyMs = responseReady;
    }
    return respondWith({ buffer, mimeType });
  } catch {
    return notFound();
  }
};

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
 * Every host but `model-preview` (asset-host exports, Electron only until the asset host moves) is resolved by Rust:
 * registered icons, Unit Viewer and Visuals pack images, campaign-map images and mod thumbnails.
 */
export const registerAssetProtocol = () => {
  protocol.handle(ASSET_SCHEME, async (request) => {
    try {
      const url = new URL(request.url);
      if (url.host === MODEL_PREVIEW_HOST) {
        // segments: [previewId, ...relative preview file path]; leading empty segment from the leading slash.
        const [, previewId, ...relativeSegments] = url.pathname
          .split("/")
          .map((segment) => decodeURIComponent(segment));
        return previewId ? await serveModelPreview(previewId, relativeSegments) : notFound();
      }
      return await serveFromRust(request.url);
    } catch (error) {
      console.error("Failed to serve asset:", request.url, error);
      return new Response(undefined, { status: 500 });
    }
  });
};
