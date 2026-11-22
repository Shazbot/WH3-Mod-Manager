import type { PackedFileBufferVisitor } from "../../src/globalSearch/searchFiles";
import type { PackGame } from "../../src/packCore/gameContext";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";

/**
 * `forEachPackedFileBuffer` over packCore readers, with the same wanted / tooLarge / unreadable /
 * stop semantics as `packFileSerializer.forEachPackedFileBuffer` (which needs Electron to import).
 * `stats.reads` counts payloads that were actually read.
 */
export const createPackFileVisitor = (game: PackGame): { visitor: PackedFileBufferVisitor; stats: { reads: number } } => {
  const stats = { reads: 0 };
  const visitor: PackedFileBufferVisitor = async (packPath, wanted, visit, options) => {
    const pack = readPackIndex(packPath, { game });
    for (const entry of pack.entries) {
      if (!wanted(entry.name)) continue;
      const packedFile = { name: entry.name, file_size: entry.file_size, start_pos: entry.start_pos, is_compressed: entry.is_compressed };
      if (options.maxFileBytes !== undefined && entry.file_size > options.maxFileBytes) {
        options.onSkipped?.(packedFile, "tooLarge");
        continue;
      }
      let buffer: Buffer;
      try {
        buffer = await readPayload(pack, entry, { game });
      } catch {
        options.onSkipped?.(packedFile, "unreadable");
        continue;
      }
      stats.reads++;
      if ((await visit(packedFile, buffer)) === false) return;
    }
  };
  return { visitor, stats };
};
