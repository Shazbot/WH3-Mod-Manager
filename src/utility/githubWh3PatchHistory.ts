import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { boundedHttpsRequest } from "./boundedHttp";

export type GithubWh3Commands = Pick<Commands, "githubWh3PatchHistory">;
export const githubWh3Native: { commands: () => GithubWh3Commands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

const PATCH_URL = "https://raw.githubusercontent.com/Shazbot/WH3-Mod-Manager/tw_updates/tw_updates/wh3.json";

export async function fetchGithubWh3PatchHistory(fetchImpl: typeof fetch = fetch): Promise<GameUpdateData[]> {
  const native = githubWh3Native.commands();
  if (native) {
    const records = await native.githubWh3PatchHistory({});
    return records.map(({ timestamp, version, files }) => ({
      timestamp,
      ...(version == null ? {} : { version }),
      ...(files == null ? {} : { files }),
    }));
  }
  const response = await boundedHttpsRequest(PATCH_URL, {}, 4 * 1024 * 1024, 15_000, fetchImpl);
  if (!response.ok) throw new Error(`GitHub returned HTTP ${response.status}`);
  const data: unknown = JSON.parse(new TextDecoder().decode(response.bytes));
  if (!Array.isArray(data)) throw new Error("GitHub patch history must be an array");
  for (const [index, item] of data.entries()) {
    if (!item || typeof item !== "object" || typeof item.timestamp !== "string")
      throw new Error(`GitHub patch history entry ${index} has an invalid timestamp`);
    if (item.version != null && typeof item.version !== "string")
      throw new Error(`GitHub patch history entry ${index} has an invalid version`);
    if (item.files != null) {
      if (!Array.isArray(item.files)) throw new Error(`GitHub patch history entry ${index} has invalid files`);
      for (const file of item.files) {
        if (!file || typeof file !== "object" || typeof file.regex !== "string" || typeof file.reason !== "string")
          throw new Error(`GitHub patch history entry ${index} has an invalid file rule`);
      }
    }
  }
  return data as GameUpdateData[];
}
