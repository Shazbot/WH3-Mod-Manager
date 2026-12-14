import type { PackedFile } from "../packFileTypes";
import type { RpfmTsvConvertArgs, RpfmTsvConvertResult } from "../backend/bindings";
import type { PackImportItem } from "./packImportTypes";
import { normalizePackFilePath } from "./packFilePathUtils";
import { getPackedFileViewerKind } from "./packFileViewing";

/** The Rust `rpfm_tsv_convert` command (`createMainCommands().rpfmTsvConvert`). */
export type RpfmTsvConverter = (args: RpfmTsvConvertArgs) => Promise<RpfmTsvConvertResult>;

export type PackedFileTextDecoder = (packedFile: PackedFile) => string | undefined;

/**
 * The packed file an imported disk file is staged into `appData.unsavedPacksData` as.
 *
 * A converted table carries the serialized `buffer` the Rust `rpfm_tsv_convert` command returns: both pack save
 * paths flatten an unsaved file with `file.buffer || Buffer.from(file.text || "")` and drop `schemaFields`.
 *
 * `decodeText` is passed in because the main process decodes a UTF-8 BOM that the viewer's shared
 * `decodePackedTextBuffer` leaves in place.
 */
export const buildImportedPackedFile = async (
  item: Pick<PackImportItem, "diskPath" | "packFilePath" | "isRpfmTsv">,
  buffer: Buffer,
  schemaPath: string,
  decodeText: PackedFileTextDecoder,
  convertRpfmTsv: RpfmTsvConverter,
): Promise<PackedFile> => {
  if (item.isRpfmTsv) {
    const { converted } = await convertRpfmTsv({
      contents: buffer.toString("utf8"),
      fallbackPackedFileName: item.packFilePath,
      sourcePath: item.diskPath,
      schemaPath,
    });
    if (!converted) throw new Error("The TSV did not contain an RPFM table metadata line");

    const tableBuffer = Buffer.from(converted.tableBytes);
    return {
      name: converted.name,
      version: converted.version ?? undefined,
      buffer: tableBuffer,
      file_size: tableBuffer.length,
      start_pos: -1,
      is_compressed: false,
    };
  }

  const importedFile: PackedFile = {
    name: normalizePackFilePath(item.packFilePath),
    buffer,
    file_size: buffer.length,
    start_pos: -1,
    is_compressed: false,
  };
  if (getPackedFileViewerKind(importedFile.name) === "text") {
    importedFile.text = decodeText(importedFile);
  }
  return importedFile;
};
