import { afterEach, describe, expect, it, vi } from "vitest";
import { boundedHttpsRequest } from "../src/utility/boundedHttp";
import { checkGithubAppUpdate, githubAppUpdateNative } from "../src/utility/githubAppUpdate";
import { fetchGithubWh3PatchHistory, githubWh3Native } from "../src/utility/githubWh3PatchHistory";
import { lookupSteamCollection, steamCollectionId, steamCollectionNative } from "../src/utility/steamCollectionLookup";

const response = (body: string, status = 200, headers?: HeadersInit) => new Response(body, { status, headers });

afterEach(() => vi.restoreAllMocks());

describe("Steam collection lookup adapter", () => {
  it("normalizes an HTTP shared-file link and preserves exact item ids and order", async () => {
    vi.spyOn(steamCollectionNative, "commands").mockReturnValue(undefined);
    const fetchImpl = vi.fn(async () =>
      response(
        '<div class="collectionHeaderContent"><span class="workshopItemTitle">Title</span></div><div class="collectionItem" id="sharedfile_90071992547409931234"></div><div class="collectionItem" id="sharedfile_7"></div>',
      ),
    ) as unknown as typeof fetch;
    const result = await lookupSteamCollection(
      " http://steamcommunity.com/sharedfiles/filedetails/?id=123&x=ignored ",
      true,
      fetchImpl,
    );
    expect(result).toEqual({ title: "Title", modIds: ["90071992547409931234", "7"] });
    expect(fetchImpl).toHaveBeenCalledWith(
      expect.objectContaining({ href: "https://steamcommunity.com/sharedfiles/filedetails/?id=123" }),
      expect.objectContaining({ headers: expect.objectContaining({}) }),
    );
  });

  it("rejects nonstandard links and malformed import ids while preview skips item ids", async () => {
    expect(() => steamCollectionId("https://steamcommunity.com:8443/sharedfiles/filedetails/?id=1")).toThrow();
    expect(() => steamCollectionId("https://steamcommunity.com/sharedfiles/filedetails/?id=1&id=2")).toThrow();
    vi.spyOn(steamCollectionNative, "commands").mockReturnValue(undefined);
    const fetchImpl = (async () =>
      response(
        '<div class="collectionHeaderContent"><span class="workshopItemTitle">Preview</span></div><div class="collectionItem" id="bad"></div>',
      )) as typeof fetch;
    await expect(
      lookupSteamCollection("https://steamcommunity.com/sharedfiles/filedetails/?id=1", false, fetchImpl),
    ).resolves.toEqual({ title: "Preview", modIds: [] });
    await expect(
      lookupSteamCollection("https://steamcommunity.com/sharedfiles/filedetails/?id=1", true, fetchImpl),
    ).rejects.toThrow();
  });

  it("dispatches through the main-only command when the addon adapter is available", async () => {
    const command = vi.fn().mockResolvedValue({ title: "Native", modIds: [] });
    vi.spyOn(steamCollectionNative, "commands").mockReturnValue({ steamCollectionLookup: command });
    await expect(
      lookupSteamCollection("https://steamcommunity.com/sharedfiles/filedetails/?id=42", false),
    ).resolves.toEqual({ title: "Native", modIds: [] });
    expect(command).toHaveBeenCalledWith({ collectionId: "42", includeItems: false });
  });
});

describe("bounded HTTP policy", () => {
  it("caps response bytes and rewrites POST to GET after a 302", async () => {
    const calls: RequestInit[] = [];
    const fetchImpl = (async (_input: RequestInfo | URL, init?: RequestInit) => {
      calls.push(init ?? {});
      return calls.length === 1 ? response("", 302, { location: "/next" }) : response("body");
    }) as typeof fetch;
    await boundedHttpsRequest(
      "https://example.test/",
      {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: "x=1",
      },
      8,
      1000,
      fetchImpl,
    );
    expect(calls[0].method).toBe("POST");
    expect(calls[1].method).toBe("GET");
    expect(calls[1].body).toBeUndefined();
    expect(new Headers(calls[1].headers).has("content-type")).toBe(false);
    await expect(
      boundedHttpsRequest("https://example.test/", {}, 2, 1000, (async () => response("long")) as typeof fetch),
    ).rejects.toThrow("size limit");
  });
});

describe("GitHub HTTP adapters", () => {
  it("checks one release response and carries notes without a platform asset", async () => {
    vi.spyOn(githubAppUpdateNative, "commands").mockReturnValue(undefined);
    const fetchImpl = (async () =>
      response(
        JSON.stringify({
          tag_name: "v2.0.0+build.2",
          html_url: "https://github.com/release",
          assets: [
            {
              name: "other.zip",
              content_type: "application/zip",
              browser_download_url: "https://github.com/other.zip",
            },
            {
              name: "another.zip",
              content_type: "application/zip",
              browser_download_url: "https://github.com/another.zip",
            },
          ],
        }),
      )) as typeof fetch;
    await expect(checkGithubAppUpdate("1.0.0+build.1", "win32", fetchImpl)).resolves.toEqual({
      updateExists: false,
      releaseNotesURL: "https://github.com/release",
    });
  });

  it("uses a sole ZIP as fallback and never retries a native failure through Node", async () => {
    vi.spyOn(githubAppUpdateNative, "commands").mockReturnValue(undefined);
    const fetchImpl = (async () =>
      response(
        JSON.stringify({
          tag_name: "2.0.0",
          assets: [{ name: "release.zip", browser_download_url: "https://github.com/release.zip" }],
        }),
      )) as typeof fetch;
    await expect(checkGithubAppUpdate("1.0.0", "win32", fetchImpl)).resolves.toEqual({
      updateExists: true,
      downloadURL: "https://github.com/release.zip",
    });
    const nativeError = new Error("native HTTP failed");
    vi.spyOn(githubAppUpdateNative, "commands").mockReturnValue({
      githubAppUpdateCheck: vi.fn().mockRejectedValue(nativeError),
    });
    const nodeFetch = vi.fn(fetchImpl);
    await expect(checkGithubAppUpdate("1.0.0", "win32", nodeFetch)).rejects.toBe(nativeError);
    expect(nodeFetch).not.toHaveBeenCalled();
  });

  it("validates patch-history data and dispatches native commands", async () => {
    vi.spyOn(githubWh3Native, "commands").mockReturnValue(undefined);
    await expect(fetchGithubWh3PatchHistory((async () => response("{}")) as typeof fetch)).rejects.toThrow("array");
    const command = vi.fn().mockResolvedValue([{ timestamp: "1" }]);
    vi.spyOn(githubWh3Native, "commands").mockReturnValue({ githubWh3PatchHistory: command });
    await expect(fetchGithubWh3PatchHistory()).resolves.toEqual([{ timestamp: "1" }]);
    expect(command).toHaveBeenCalledWith({});
  });
});
