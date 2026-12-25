import { readFileSync } from "node:fs";
import * as path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import {
  assetUrl,
  iconAssetUrl,
  mapCacheImageUrl,
  modThumbnailUrl,
  modelPreviewAssetUrl,
  normalizeAssetPath,
  unitAssetUrl,
  visualsDdsPreviewUrl,
} from "../src/assetUrls";
import { getModThumbnailSrc } from "../src/utility/frontend/modDisplay";

describe("asset URLs", () => {
  it("survives the characters a pack path is full of", () => {
    const url = new URL(iconAssetUrl(3, "ui\\campaign ui\\skills\\wh_main_skill.png"));

    expect(url.protocol).toBe("whmm:");
    expect(url.host).toBe("icon");
    // Decoding the last segment has to hand back exactly the path the pack knows it by: backslashes
    // and spaces both have to survive a round trip through a standard scheme's URL parser.
    expect(decodeURIComponent(url.pathname.split("/")[2])).toBe("ui\\campaign ui\\skills\\wh_main_skill.png");
  });

  it("carries the generation, so a rebuilt icon is not served from Chromium's cache", () => {
    expect(iconAssetUrl(1, "ui\\a.png")).not.toBe(iconAssetUrl(2, "ui\\a.png"));
  });

  it("scopes a unit viewer asset to its session", () => {
    const url = new URL(unitAssetUrl("session-1", "ui\\units\\icons\\unit_a.png"));

    expect(url.host).toBe("unit-asset");
    const [, sessionId, assetPath] = url.pathname.split("/").map((segment) => decodeURIComponent(segment));
    expect(sessionId).toBe("session-1");
    expect(assetPath).toBe("ui\\units\\icons\\unit_a.png");
  });

  it("scopes a Visuals DDS preview to its session and carries the preferred pack", () => {
    const url = new URL(visualsDdsPreviewUrl("session-1", "Variants/Textures/A B.dds", "C:\\mods\\x y.pack"));

    expect(url.host).toBe("visuals-dds");
    const [, sessionId, assetPath] = url.pathname.split("/").map((segment) => decodeURIComponent(segment));
    expect(sessionId).toBe("session-1");
    expect(assetPath).toBe("variants\\textures\\a b.dds");
    expect(url.searchParams.get("pack")).toBe("C:\\mods\\x y.pack");
    expect(new URL(visualsDdsPreviewUrl("session-1", "a.dds")).search).toBe("");
  });

  it("points a model preview at the file the host actually wrote", () => {
    expect(new URL(modelPreviewAssetUrl("p1")).pathname).toBe("/p1/model.glb");
    expect(new URL(modelPreviewAssetUrl("p1", "animations.glb")).pathname).toBe("/p1/animations.glb");
  });

  it("normalises the way pack paths are compared everywhere else", () => {
    expect(normalizeAssetPath("UI/Campaign UI/Skills/A.PNG")).toBe("ui\\campaign ui\\skills\\a.png");
    // Which means two spellings of one path address the same asset.
    expect(iconAssetUrl(1, "UI\\A.png")).toBe(iconAssetUrl(1, "ui/a.png"));
  });
});

describe("the shared asset URL vectors", () => {
  // `native/crates/whmm-backend/src/app/asset_url.rs` parses and builds the same file, so both shells and the Rust resolver agree.
  type Vector = {
    host: string;
    path: string;
    segments: string[];
    query?: string;
    electron: string;
    tauri: string;
    tauriLinux: string;
  };
  const vectors = (
    JSON.parse(readFileSync(path.join(__dirname, "fixtures", "assetUrlVectors.json"), "utf8")) as { vectors: Vector[] }
  ).vectors;

  afterEach(() => {
    delete (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;
  });

  /** The base of each shell: what `SHELL_BASE` (`asset_url.rs`) hands the Tauri pages per system. */
  const tauriBases = (vector: Vector) => [
    ["http://whmm.localhost", vector.tauri],
    ["whmm://localhost", vector.tauriLinux],
  ];

  it("builds whmm://<host>/<path> for Electron and <base>/<host>/<path> for Tauri", () => {
    for (const vector of vectors) {
      expect(assetUrl(vector.host, vector.path)).toBe(vector.electron);
      for (const [base, url] of tauriBases(vector)) {
        (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__ = base;
        expect(assetUrl(vector.host, vector.path)).toBe(url);
      }
      delete (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;
    }
  });

  it("builds the mod thumbnail URL of a path the vectors list", () => {
    const vector = vectors[0];
    expect(modThumbnailUrl(vector.segments[0])).toBe(vector.electron);
  });

  it("never points a Tauri page at a thumbnail path on disk, packaged or not", () => {
    const mod = { imgPath: "C:\\mods\\a.png" } as Mod;
    expect(getModThumbnailSrc(mod, false)).toBe(mod.imgPath);
    (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__ = "http://whmm.localhost";
    expect(getModThumbnailSrc(mod, false)).toBe("http://whmm.localhost/mod-thumbnail/C%3A%5Cmods%5Ca.png");
    delete (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;
  });

  it("versions only the protocol address of a thumbnail, so an overwritten image is fetched again", () => {
    const mod = { imgPath: "C:\\mods\\a.png", imgVersion: 17 } as Mod;
    expect(getModThumbnailSrc(mod, false)).toBe(mod.imgPath);
    (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__ = "http://whmm.localhost";
    expect(getModThumbnailSrc(mod, false)).toBe("http://whmm.localhost/mod-thumbnail/C%3A%5Cmods%5Ca.png?v=17");
    delete (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;
  });

  it("builds the URL of every host the way the Rust builders do (the same vectors)", () => {
    const build = (vector: Vector) => {
      const [first, second] = vector.segments;
      switch (vector.host) {
        case "mod-thumbnail":
          return modThumbnailUrl(first);
        case "icon":
          return iconAssetUrl(Number(first), second);
        case "unit-asset":
          return unitAssetUrl(first, second);
        case "visuals-dds":
          return visualsDdsPreviewUrl(
            first,
            second,
            vector.query ? new URLSearchParams(vector.query).get("pack")! : undefined,
          );
        case "map-cache":
          return mapCacheImageUrl(first, second.replace(/\.png$/, ""));
        default:
          throw new Error(vector.host);
      }
    };
    for (const vector of vectors) {
      expect(build(vector), vector.electron).toBe(vector.electron);
      for (const [base, url] of tauriBases(vector)) {
        (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__ = base;
        expect(build(vector), url).toBe(url);
      }
      delete (globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__;
    }
  });
});
