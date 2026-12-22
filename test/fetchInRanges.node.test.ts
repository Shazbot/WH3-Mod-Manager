import { afterEach, describe, expect, it, vi } from "vitest";

import { fetchInRanges, needsRangedFetch } from "../src/utility/fetchInRanges";

const BYTES = Uint8Array.from({ length: 10 }, (_, index) => index);

/** A server that answers `Range: bytes=a-b` with 206, unless `ranges` is false. */
const serve = (ranges = true, broken?: number) => {
  const asked: string[] = [];
  vi.stubGlobal("fetch", async (_url: string, init: { headers: { Range: string } }) => {
    asked.push(init.headers.Range);
    const [start, end] = init.headers.Range.slice("bytes=".length).split("-").map(Number);
    if (start === broken) return new Response(null, { status: 404 });
    if (!ranges) return new Response(BYTES);
    const last = Math.min(end, BYTES.length - 1);
    return new Response(BYTES.slice(start, last + 1), {
      status: 206,
      headers: { "Content-Range": `bytes ${start}-${last}/${BYTES.length}`, "Content-Type": "image/png" },
    });
  });
  return asked;
};
const bytesOf = async (blob: Blob) => [...new Uint8Array(await blob.arrayBuffer())];

afterEach(() => vi.unstubAllGlobals());

describe("fetchInRanges", () => {
  it("joins the pieces in order", async () => {
    const asked = serve();
    const blob = await fetchInRanges("u", 3);
    expect(await bytesOf(blob)).toEqual([...BYTES]);
    expect(blob.type).toBe("image/png");
    expect(asked.sort()).toEqual(["bytes=0-2", "bytes=3-5", "bytes=6-8", "bytes=9-11"]);
  });

  it("takes a whole answer when ranges are ignored, and fails on a missing piece", async () => {
    expect(await bytesOf(await (serve(false), fetchInRanges("u", 3)))).toEqual([...BYTES]);
    serve(true, 6);
    await expect(fetchInRanges("u", 3)).rejects.toThrow("status 404");
  });

  it("is only for the Tauri map images on Windows", () => {
    expect(needsRangedFetch("whmm://map-cache/h/background.png")).toBe(false);
    vi.stubGlobal("__WHMM_ASSET_BASE__", "http://whmm.localhost");
    expect(needsRangedFetch("http://whmm.localhost/map-cache/h/background.png")).toBe(true);
    expect(needsRangedFetch("http://whmm.localhost/icon/1/a.png")).toBe(false);
    vi.stubGlobal("__WHMM_ASSET_BASE__", "whmm://localhost");
    expect(needsRangedFetch("whmm://localhost/map-cache/h/background.png")).toBe(false);
  });
});
