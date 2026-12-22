/**
 * Tauri's asset protocol holds about ten times a response's size in the app process while WebView2 takes it over, so a
 * large map image (about 100 MB) is fetched in pieces (docs/NATIVE.md, "Asset protocol hosts").
 */
import { httpAssetBase } from "../assetUrls";

/**
 * Map images of the Tauri shell on Windows, where the asset base is an `http` address. Electron streams them, and
 * WebKitGTK (Linux, `whmm://localhost`) loads them at once with less memory than in pieces (docs/NATIVE.md).
 */
export const needsRangedFetch = (url: string) => {
  const base = httpAssetBase();
  return !!base?.startsWith("http://") && url.startsWith(`${base}/map-cache/`);
};

const CHUNK_BYTES = 16 * 1024 * 1024;
const CHUNKS_AT_ONCE = 2;

/** The whole resource as one blob, read with `Range` requests; a server that ignores them answers it in one. */
export const fetchInRanges = async (url: string, chunkBytes = CHUNK_BYTES): Promise<Blob> => {
  const get = async (start: number) => {
    const response = await fetch(url, { headers: { Range: `bytes=${start}-${start + chunkBytes - 1}` } });
    if (!response.ok) throw new Error(`${url}: status ${response.status}`);
    return response;
  };
  const first = await get(0);
  if (first.status !== 206) return first.blob();
  const total = Number(first.headers.get("Content-Range")?.split("/")[1]);
  if (!Number.isSafeInteger(total)) throw new Error(`${url}: no total size`);
  const type = first.headers.get("Content-Type") ?? "";
  const parts: Blob[] = [await first.blob()];
  const count = Math.ceil(total / chunkBytes);
  let next = 1;
  await Promise.all(
    Array.from({ length: CHUNKS_AT_ONCE }, async () => {
      while (next < count) {
        const index = next++;
        const response = await get(index * chunkBytes);
        if (response.status !== 206) throw new Error(`${url}: status ${response.status}`);
        parts[index] = await response.blob();
      }
    }),
  );
  const whole = new Blob(parts, { type });
  if (whole.size !== total) throw new Error(`${url}: ${whole.size} of ${total} bytes`);
  return whole;
};
