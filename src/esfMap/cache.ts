import * as fs from "fs";
import * as nodePath from "path";
import type { AssetBytes } from "../assetUrls";
import { esfMapImageDir } from "../backend/esfMap";

const SHA256_HEX = /^[a-f0-9]{64}$/;

/**
 * Serves one map image to the `whmm://map-cache/<sha256>/<name>.png` protocol. The backend writes the files
 * (content addressed, `esf_map`); this only reads them back.
 */
export const resolveEsfMapCachedImage = async (
  userDataPath: string,
  contentHash: string,
  imageName: string,
): Promise<AssetBytes | undefined> => {
  if (!SHA256_HEX.test(contentHash)) return undefined;
  if (imageName !== "background" && imageName !== "background-text") return undefined;
  try {
    return {
      buffer: await fs.promises.readFile(nodePath.join(esfMapImageDir(userDataPath), `${contentHash}.png`)),
      mimeType: "image/png",
    };
  } catch {
    return undefined;
  }
};
