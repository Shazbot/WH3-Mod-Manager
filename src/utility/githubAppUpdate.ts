import { newerVersion } from "gh-release-fetch";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { boundedHttpsRequest } from "./boundedHttp";

export type GithubAppUpdateCommands = Pick<Commands, "githubAppUpdateCheck">;
export const githubAppUpdateNative: { commands: () => GithubAppUpdateCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

const RELEASE_URL = "https://api.github.com/repos/Shazbot/WH3-Mod-Manager/releases/latest";

async function nodeCheck(currentVersion: string, platform: string, fetchImpl: typeof fetch): Promise<ModUpdateExists> {
  const response = await boundedHttpsRequest(
    RELEASE_URL,
    {
      headers: { "User-Agent": "WH3-Mod-Manager" },
    },
    4 * 1024 * 1024,
    15_000,
    fetchImpl,
  );
  if (response.status === 404) return { updateExists: false };
  if (response.status === 403 && response.headers.get("x-ratelimit-remaining") === "0")
    throw new Error("GitHub API rate limit exceeded");
  if (!response.ok) throw new Error(`GitHub returned HTTP ${response.status}`);
  const release = JSON.parse(new TextDecoder().decode(response.bytes)) as {
    tag_name?: string;
    html_url?: string;
    assets?: Array<{ name?: string; content_type?: string; browser_download_url?: string }>;
  };
  if (release.tag_name == null) return { updateExists: false };
  if (typeof release.tag_name !== "string") throw new Error("GitHub release tag is invalid");
  if (!release.tag_name.trim()) return { updateExists: false };
  if (!newerVersion(release.tag_name.trim().replace(/^v/, ""), currentVersion.trim().replace(/^v/, "")))
    return { updateExists: false };
  if (release.assets != null && !Array.isArray(release.assets)) throw new Error("GitHub release assets are invalid");
  const zipAssets = (release.assets ?? []).filter(
    (asset) =>
      asset &&
      typeof asset === "object" &&
      (asset.content_type === "application/x-zip-compressed" ||
        asset.content_type === "application/zip" ||
        asset.name?.toLowerCase().endsWith(".zip")),
  );
  const platformAssetPattern =
    platform === "win32"
      ? /(?:^|[-_.])(?:windows?|win32|win64)(?:[-_.]|$)/i
      : platform === "darwin"
        ? /(?:^|[-_.])(?:darwin|mac|osx)(?:[-_.]|$)/i
        : /(?:^|[-_.])linux(?:[-_.]|$)/i;
  const asset =
    [...zipAssets].reverse().find((item) => platformAssetPattern.test(item.name ?? "")) ||
    (zipAssets.length === 1 ? zipAssets[0] : undefined);
  return {
    updateExists: Boolean(asset),
    ...(asset?.browser_download_url ? { downloadURL: asset.browser_download_url } : {}),
    ...(release.html_url ? { releaseNotesURL: release.html_url } : {}),
  };
}

export async function checkGithubAppUpdate(
  currentVersion: string,
  platform: string,
  fetchImpl: typeof fetch = fetch,
): Promise<ModUpdateExists> {
  const native = githubAppUpdateNative.commands();
  if (native) {
    const result = await native.githubAppUpdateCheck({ currentVersion, platform });
    return {
      updateExists: result.updateExists,
      ...(result.downloadURL ? { downloadURL: result.downloadURL } : {}),
      ...(result.releaseNotesURL ? { releaseNotesURL: result.releaseNotesURL } : {}),
    };
  }
  return nodeCheck(currentVersion, platform, fetchImpl);
}
