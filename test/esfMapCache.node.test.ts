import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import { esfMapImageDir } from "../src/backend/esfMap";
import { resolveEsfMapCachedImage } from "../src/esfMap/cache";

const temporaryDirectories: string[] = [];
const HASH = "a".repeat(64);

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});

describe("ESF map cached images (the whmm://map-cache/ protocol)", () => {
  it("serves the content-addressed files the backend wrote and nothing else", async () => {
    const userData = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-map-images-"));
    temporaryDirectories.push(userData);
    fs.mkdirSync(esfMapImageDir(userData), { recursive: true });
    fs.writeFileSync(path.join(esfMapImageDir(userData), `${HASH}.png`), "png bytes");

    const served = await resolveEsfMapCachedImage(userData, HASH, "background");
    expect(served?.mimeType).toBe("image/png");
    expect(served?.buffer.toString()).toBe("png bytes");
    expect((await resolveEsfMapCachedImage(userData, HASH, "background-text"))?.buffer.toString()).toBe("png bytes");

    expect(await resolveEsfMapCachedImage(userData, "b".repeat(64), "background")).toBeUndefined();
    expect(await resolveEsfMapCachedImage(userData, HASH, "other")).toBeUndefined();
    expect(await resolveEsfMapCachedImage(userData, "../../secret", "background")).toBeUndefined();
    expect(await resolveEsfMapCachedImage(userData, HASH.toUpperCase(), "background")).toBeUndefined();
  });
});
