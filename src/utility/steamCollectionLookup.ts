import * as cheerio from "cheerio";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { boundedHttpsRequest } from "./boundedHttp";
import { steamCollectionId } from "./steamCollectionId";

export { steamCollectionId } from "./steamCollectionId";

export type SteamCollectionCommands = Pick<Commands, "steamCollectionLookup">;
export const steamCollectionNative: { commands: () => SteamCollectionCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

async function nodeLookup(
  collectionId: string,
  includeItems: boolean,
  fetchImpl: typeof fetch,
): Promise<{ title: string; modIds: string[] }> {
  const response = await boundedHttpsRequest(
    `https://steamcommunity.com/sharedfiles/filedetails/?id=${collectionId}`,
    {},
    8 * 1024 * 1024,
    15_000,
    fetchImpl,
  );
  if (!response.ok) throw new Error(`Steam returned HTTP ${response.status}`);
  const $ = cheerio.load(new TextDecoder().decode(response.bytes));
  const title = $(".collectionHeaderContent").find(".workshopItemTitle").text();
  const modIds: string[] = [];
  if (includeItems) {
    let malformed = false;
    $(".collectionItem").each((_, elem) => {
      const id = $(elem).attr("id") ?? "";
      const match = /^sharedfile_([0-9]+)$/.exec(id);
      if (match) modIds.push(match[1]);
      else malformed = true;
    });
    if (malformed) throw new Error("Steam collection contains an invalid item id");
  }
  return { title, modIds };
}

export async function lookupSteamCollection(
  input: string,
  includeItems: boolean,
  fetchImpl: typeof fetch = fetch,
): Promise<{ title: string; modIds: string[] }> {
  const collectionId = steamCollectionId(input);
  const native = steamCollectionNative.commands();
  if (native) return native.steamCollectionLookup({ collectionId, includeItems });
  return nodeLookup(collectionId, includeItems, fetchImpl);
}
