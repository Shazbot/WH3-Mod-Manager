/**
 * How an image inside the game's packs is addressed.
 *
 * Split from the protocol handler itself so the renderer can build these URLs without importing
 * anything from electron's main process.
 */
export const ASSET_SCHEME = "whmm";

/**
 * Where asset URLs point. Electron serves them on the `whmm` scheme (`whmm://<host>/<path>`); the Tauri shell sets
 * `window.__WHMM_ASSET_BASE__` before the page runs (`http://whmm.localhost` in WebView2, `whmm://localhost` in
 * WebKitGTK; `SHELL_BASE` in `asset_url.rs`), and the host becomes the first path segment (`<base>/<host>/<path>`). `test/fixtures/assetUrlVectors.json` holds
 * the URLs both shells must build and parse the same way (the Rust side reads the same file).
 */
export const assetUrl = (host: string, path: string) => {
  const base = httpAssetBase();
  return base ? `${base}/${host}/${path}` : `${ASSET_SCHEME}://${host}/${path}`;
};

/** Set only by the Tauri shell, whose page may not load `file://` resources. */
export const httpAssetBase = () => (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;

/** An image out of a pack: the bytes as read, and what to serve them as. */
export interface AssetBytes {
  buffer: Buffer;
  mimeType: string;
}

/**
 * Fixed, lowercase hosts: a standard scheme lowercases and normalises the host, so nothing that
 * carries meaning may live there. Everything variable goes in the path, URI encoded.
 */
export const ICON_HOST = "icon";
export const UNIT_ASSET_HOST = "unit-asset";
export const MOD_THUMBNAIL_HOST = "mod-thumbnail";
export const MODEL_PREVIEW_HOST = "model-preview";
export const MAP_CACHE_HOST = "map-cache";
export const VISUALS_DDS_HOST = "visuals-dds";

/**
 * Pack paths are compared case insensitively everywhere else, and a URL round trip is not
 * guaranteed to preserve case, so both ends normalise the same way.
 */
export const normalizeAssetPath = (assetPath: string) => assetPath.replace(/\//g, "\\").toLowerCase();

/**
 * An icon a feature has already read out of its packs.
 *
 * The generation is a cache buster, not part of the identity: the handler resolves by path alone, so
 * a view holding a URL from an earlier generation gets the current bytes. Without it, enabling a mod
 * that replaces an icon would leave Chromium serving what it cached under the same URL.
 */
export const iconAssetUrl = (generation: number, iconPath: string) =>
  assetUrl(ICON_HOST, `${generation}/${encodeURIComponent(normalizeAssetPath(iconPath))}`);

/**
 * A unit viewer image, resolved out of the packs its session was opened with.
 *
 * The session id doubles as the cache buster: a new catalog is a new session, and the images it
 * serves are the ones that mod list resolves to.
 */
export const unitAssetUrl = (sessionId: string, assetPath: string) =>
  assetUrl(UNIT_ASSET_HOST, `${encodeURIComponent(sessionId)}/${encodeURIComponent(normalizeAssetPath(assetPath))}`);

/**
 * A preview-sized PNG of a DDS referenced from Visuals source, resolved out of that session's packs.
 * The session id is the cache buster; the optional pack is the one the referencing file came from.
 */
export const visualsDdsPreviewUrl = (sessionId: string, assetPath: string, preferredPackPath?: string) =>
  assetUrl(
    VISUALS_DDS_HOST,
    `${encodeURIComponent(sessionId)}/${encodeURIComponent(normalizeAssetPath(assetPath))}${
      preferredPackPath ? `?pack=${encodeURIComponent(preferredPackPath)}` : ""
    }`,
  );

/**
 * A GLB exported by WH3AssetHost for the Visuals panel. The id is random per export, so the URL is
 * immutable for the lifetime of that preview and Chromium can cache it safely while Three.js loads it.
 */
export const modelPreviewAssetUrl = (previewId: string, fileName = "model.glb") =>
  assetUrl(MODEL_PREVIEW_HOST, `${encodeURIComponent(previewId)}/${encodeURIComponent(fileName)}`);

/**
 * A mod's thumbnail, addressed by where it sits on disk.
 *
 * Not normalised the way pack paths are: this is a real filesystem path, it is matched against the
 * path the mod was built with, and lowercasing it would not survive a case sensitive filesystem.
 */
export const modThumbnailUrl = (imgPath: string) => assetUrl(MOD_THUMBNAIL_HOST, encodeURIComponent(imgPath));

/** A content-addressed PNG externalised from the campaign-map disk cache. */
export const mapCacheImageUrl = (contentHash: string, imageName: string) =>
  assetUrl(MAP_CACHE_HOST, `${encodeURIComponent(contentHash)}/${encodeURIComponent(imageName)}.png`);
