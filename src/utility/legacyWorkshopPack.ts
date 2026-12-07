import * as fs from "fs";
import * as nodePath from "path";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { rethrowNativeError, toUtf16Units } from "./launchIoNative";
import { boundedHttpsRequest } from "./boundedHttp";

export type LegacyWorkshopCommands = Pick<Commands, "legacyWorkshopMaterialize"> &
  Partial<Pick<Commands, "steamLegacyPackName">>;

/** Tests can replace the native command while production uses the loaded addon when available. */
export const legacyWorkshopNative: { commands: () => LegacyWorkshopCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

export const LEGACY_WORKSHOP_BIN_REGEX = /_legacy\.bin$/i;

export const isLegacyWorkshopBin = (name: string) => LEGACY_WORKSHOP_BIN_REGEX.test(name);

const DETAILS_URL = "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";
const FETCH_TIMEOUT_MS = 5000;

type FetchLike = typeof fetch;

/** Resolves the original pack name of a legacy workshop item via Steam's public API. */
export async function resolveLegacyPackName(workshopId: string, fetchImpl?: FetchLike): Promise<string> {
  if (!fetchImpl) {
    const native = legacyWorkshopNative.commands();
    if (native?.steamLegacyPackName) {
      try {
        return (await native.steamLegacyPackName({ workshopId })).packName;
      } catch {
        return `${workshopId}.pack`;
      }
    }
  }
  const fallback = `${workshopId}.pack`;
  const fetcher = fetchImpl ?? fetch;
  try {
    const response = await boundedHttpsRequest(
      DETAILS_URL,
      {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: `itemcount=1&publishedfileids[0]=${encodeURIComponent(workshopId)}`,
      },
      1024 * 1024,
      FETCH_TIMEOUT_MS,
      fetcher,
    );
    if (!response.ok) return fallback;
    const json = JSON.parse(new TextDecoder().decode(response.bytes));
    const filename = json?.response?.publishedfiledetails?.[0]?.filename;
    if (typeof filename !== "string") return fallback;
    const name = nodePath.posix.basename(filename.replaceAll("\\", "/")).trim();
    // oxlint-disable-next-line no-control-regex -- Windows filenames reject ASCII control characters.
    if (!/\.pack$/i.test(name) || name.length <= 5 || /[<>:"/\\|?*\u0000-\u001f]/.test(name)) return fallback;
    return name;
  } catch {
    return fallback;
  }
}

const inFlight = new Map<string, Promise<string | undefined>>();

/**
 * Legacy (Shogun 2) workshop items download as `<ugchandle>_legacy.bin`. Creates a hardlink (or copy)
 * named after the original pack next to it. Returns the pack file name if one was created.
 */
export function ensureLegacyWorkshopPack(
  contentSubfolder: string,
  workshopId: string,
  log: (msg: string) => void,
  fetchImpl?: FetchLike,
): Promise<string | undefined> {
  const key = nodePath.resolve(contentSubfolder);
  const existing = inFlight.get(key);
  if (existing) return existing;
  const promise = createLegacyPack(contentSubfolder, workshopId, log, fetchImpl).finally(() => inFlight.delete(key));
  inFlight.set(key, promise);
  return promise;
}

async function createLegacyPack(
  contentSubfolder: string,
  workshopId: string,
  log: (msg: string) => void,
  fetchImpl?: FetchLike,
): Promise<string | undefined> {
  const files = await fs.promises.readdir(contentSubfolder);
  if (files.some((file) => /\.pack$/i.test(file))) return undefined;
  const bin = files.find(isLegacyWorkshopBin);
  if (!bin) return undefined;

  const packName = await resolveLegacyPackName(workshopId, fetchImpl);
  const native = legacyWorkshopNative.commands();
  if (native) {
    try {
      const result = await native.legacyWorkshopMaterialize({
        contentFolderUnits: toUtf16Units(contentSubfolder),
        sourceBasename: bin,
        destinationBasename: packName,
      });
      if (result.outcome === "linked") log(`Linked legacy workshop file ${bin} as ${packName}`);
      else if (result.outcome === "copied") log(`Copied legacy workshop file ${bin} as ${packName}`);
      else if (result.outcome === "already_exists") return packName;
      else {
        const code = result.errorCode ? `${result.errorCode}: ` : "";
        log(`ERROR: could not create ${packName} from ${bin}: ${code}${result.errorMessage ?? "unknown error"}`);
        return undefined;
      }
      return packName;
    } catch (error) {
      try {
        rethrowNativeError(error);
      } catch (nativeErrorValue) {
        log(`ERROR: could not create ${packName} from ${bin}: ${nativeErrorValue}`);
      }
      return undefined;
    }
  }

  const binPath = nodePath.join(contentSubfolder, bin);
  const packPath = nodePath.join(contentSubfolder, packName);
  try {
    await fs.promises.link(binPath, packPath);
    log(`Linked legacy workshop file ${bin} as ${packName}`);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code === "EEXIST") return packName;
    try {
      await fs.promises.copyFile(binPath, packPath, fs.constants.COPYFILE_EXCL);
      log(`Copied legacy workshop file ${bin} as ${packName}`);
    } catch (copyErr) {
      if ((copyErr as NodeJS.ErrnoException).code === "EEXIST") return packName;
      log(`ERROR: could not create ${packName} from ${bin}: ${copyErr}`);
      return undefined;
    }
  }
  return packName;
}
