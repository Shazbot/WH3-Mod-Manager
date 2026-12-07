import * as cheerio from "cheerio";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { boundedHttpsRequest } from "./boundedHttp";

export type SteamCollectionCommands = Pick<Commands, "steamCollectionLookup">;
export const steamCollectionNative: { commands: () => SteamCollectionCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

export function steamCollectionId(input: string): string {
  const value = input.trim();
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    throw new Error("Invalid Steam collection URL");
  }
  if (
    !["http:", "https:"].includes(url.protocol) ||
    url.hostname.toLowerCase() !== "steamcommunity.com" ||
    url.port !== "" ||
    url.username ||
    url.password ||
    !/^\/sharedfiles\/filedetails\/?$/.test(url.pathname)
  )
    throw new Error("Invalid Steam collection URL");
  const ids = url.searchParams.getAll("id");
  if (ids.length !== 1 || !/^[0-9]+$/.test(ids[0])) throw new Error("Invalid Steam collection id");
  return ids[0];
}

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
