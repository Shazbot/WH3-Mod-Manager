import { mkdtemp, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import { createMainCommands } from "../../src/backend/main";
import { requireNativeBinding } from "../../src/native/loader";
import type { DBVersion } from "../../src/packFileTypes";

/**
 * Writes a `schema_wh3.json.zst` holding `tables` into a fresh temporary folder (the Rust RPFM TSV converter reads the
 * schema from a file) and returns its path. The caller removes `path.dirname(result)`.
 */
export const writeTestSchema = async (tables: Record<string, DBVersion[]>): Promise<string> => {
  const folder = await mkdtemp(path.join(tmpdir(), "whmm-tsv-schema-"));
  const schemaPath = path.join(folder, "schema_wh3.json.zst");
  const json = Buffer.from(JSON.stringify({ definitions: tables }));
  await writeFile(schemaPath, await requireNativeBinding("test schema").zstdCompress(json, 3));
  return schemaPath;
};

/** The Rust `rpfm_tsv_convert` command, as the import staging and the launch call it. */
export const convertRpfmTsvNative = (args: Parameters<ReturnType<typeof createMainCommands>["rpfmTsvConvert"]>[0]) =>
  createMainCommands().rpfmTsvConvert(args);
