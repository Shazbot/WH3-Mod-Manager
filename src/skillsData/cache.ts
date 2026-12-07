import { readPackedFileBuffersFromIndex } from "../packFileSerializer";
import type { PackGame } from "../packCore/gameContext";
import { Pack } from "../packFileTypes";
import { getPackedFileMimeType } from "../utility/packFileViewing";
import type { AssetBytes } from "../assetUrls";
import Trie, { type KeyedLookup } from "../utility/trie";

// The skills data itself is built by the Rust backend; these two helpers are still shared with the other features.

export const getLocsFromPacks = (packs: Pack[], getLocsTrie: (pack: Pack) => Trie<string> | undefined) => {
  const locs: Record<string, KeyedLookup<string>> = {};
  for (const pack of packs) {
    const locsTrie = getLocsTrie(pack);
    if (locsTrie) locs[pack.name] = locsTrie;
  }
  return locs;
};

/**
 * The icon files themselves, as the bytes read out of the packs.
 *
 * Kept as buffers rather than base64: these are served to the renderer over the asset protocol now,
 * and encoding them was both a third more memory and a string per icon that nothing could evict.
 */
export const loadIconsFromPacks = async (packs: Pack[], iconPaths: string[], game?: PackGame) => {
  const icons: Record<string, AssetBytes> = {};
  for (const pack of packs) {
    const payloads = await readPackedFileBuffersFromIndex(pack, iconPaths, game);
    for (const iconPath of iconPaths) {
      const buffer = payloads.get(iconPath);
      if (!buffer) continue;
      icons[iconPath] = {
        buffer,
        mimeType: getPackedFileMimeType(iconPath) || "image/png",
      };
    }
  }
  return icons;
};
