import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { loadPackedTable } from "../../src/automation/tables";
import { normalizeInternalPackPath } from "../../src/automation/filesystem";
import { getNativeBinding } from "../../src/native/loader";
import { getSchemaFilePath, getSchemaForGame } from "../../src/schema";
import { parseDBTablePath } from "../../src/utility/packFileHelpers";
import { patchDbTableCells, rewriteDbTableRows } from "../../src/packCore/dbCodec";
import { openRawPackReadSession, readPackIndex } from "../../src/packCore/packFile";
import {
  loadNativeSchema,
  parseDbTableNative,
  parseLocTableNative,
  patchDbTableCellsNative,
  type NativeCellPatch,
  type NativeParsedDbTable,
} from "../../src/packCore/nativeDbCodec";
import type { ParsedDbTable } from "../../src/packCore/types";
import { firstDifference, toComparable } from "../helpers/dbComparable";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();

type Outcome = { ok: true; table: unknown } | { ok: false; message: string };

/** Value a parsed cell re-serialises from, in the Rust patch encoding. */
const cellValue = (type: string, fields: { val: unknown }[]): unknown => {
  switch (type) {
    case "StringU8":
      return fields[1].val;
    case "OptionalStringU8":
      return fields.length === 1 ? null : fields[2].val;
    default:
      return fields[0].val;
  }
};

describe.skipIf(!enabled)("native DB codec vs TS on vanilla packs", () => {
  it(
    "db.pack tables and local_en.pack locs: parse, selection and byte-exact rewrites",
    async () => {
      const started = Date.now();
      const schemaMap = await getSchemaForGame("wh3");
      const nativeSchema = loadNativeSchema(getSchemaFilePath("wh3"))!;
      const provider = async () => schemaMap;
      const stats = { tables: 0, locs: 0, rows: 0, cells: 0, rejectedByBoth: 0, skippedNonTable: 0 };
      const mismatches: string[] = [];
      const rejected: Record<string, number> = {};
      const note = (name: string, what: string) => mismatches.push(`${name}: ${what}`);

      for (const packName of ["db.pack", "local_en.pack"]) {
        const file = path.join(dataDir, packName);
        if (!fs.existsSync(file)) continue;
        const pack = readPackIndex(file, { game: "wh3" });
        const session = await openRawPackReadSession(pack);
        try {
          for (const entry of pack.entries) {
            const isLoc = entry.name.toLowerCase().endsWith(".loc");
            if (isLoc !== (packName === "local_en.pack")) continue;
            const buf = Buffer.from(await session.readPayload(entry));
            const packedPath = normalizeInternalPackPath(entry.name);
            let parsedTs: ParsedDbTable | undefined;
            const ts: Outcome = await loadPackedTable(entry.name, buf, provider).then(
              (loaded) => {
                parsedTs = loaded.parsed;
                return { ok: true as const, table: toComparable(loaded.parsed) };
              },
              (error: Error) => ({ ok: false as const, message: error.message }),
            );
            if (!ts.ok && ts.message.startsWith("Packed path is not a DB table")) {
              stats.skippedNonTable++;
              continue;
            }
            const dbName = isLoc ? "" : (parseDBTablePath(packedPath.toLowerCase())?.dbName ?? "");
            let nativeJson: NativeParsedDbTable | undefined;
            let nativeOutcome: Outcome;
            try {
              nativeJson = isLoc
                ? parseLocTableNative(buf)
                : parseDbTableNative(buf, { nativeSchema, table: dbName, label: packedPath });
              nativeOutcome = { ok: true, table: nativeJson };
            } catch (error) {
              const message = (error as Error).message;
              nativeOutcome = { ok: false, message: isLoc ? `Invalid LOC table ${packedPath}: ${message}` : message };
            }
            if (isLoc) stats.locs++;
            else stats.tables++;
            if (!ts.ok || !nativeOutcome.ok) {
              if (!ts.ok && !nativeOutcome.ok && ts.message === nativeOutcome.message) {
                stats.rejectedByBoth++;
                rejected[ts.message] = (rejected[ts.message] ?? 0) + 1;
              } else {
                note(
                  entry.name,
                  `outcome differs: ts=${JSON.stringify(ts)} native=${JSON.stringify(nativeOutcome)}`.slice(0, 400),
                );
              }
              continue;
            }
            const diff = firstDifference(nativeOutcome.table, ts.table);
            if (diff) note(entry.name, `parse differs at ${diff}`.slice(0, 300));
            stats.rows += parsedTs!.rows.length;
            for (const row of parsedTs!.rows) stats.cells += row.cells.length;

            // Rewrites. Native with no patches, and every cell re-serialised from its parsed value.
            const target = isLoc ? ("loc" as const) : { nativeSchema, table: dbName };
            const noPatch = patchDbTableCellsNative(buf, target, []);
            if (!noPatch?.equals(buf)) note(entry.name, "native rewrite without patches differs");
            const patches: NativeCellPatch[] = [];
            nativeJson!.rows.forEach((row, rowIndex) =>
              row.cells.forEach((cell) =>
                patches.push({
                  rowIndex,
                  fieldIndex: cell.fieldIndex,
                  value: cellValue(nativeJson!.schema.fields[cell.fieldIndex].field_type, cell.fields) as never,
                }),
              ),
            );
            const full = patchDbTableCellsNative(buf, target, patches);
            if (!full?.equals(buf)) {
              const at = full ? buf.findIndex((byte, i) => full[i] !== byte) : -1;
              let offset = parsedTs!.preamble.dataPosition;
              let where = "outside cells";
              for (const row of parsedTs!.rows) {
                for (const cell of row.cells) {
                  if (at >= offset && at < offset + cell.bytes.length) {
                    where = `${parsedTs!.schema.fields[cell.fieldIndex].field_type} cell bytes ${cell.bytes.toString("hex")} vs ${full?.subarray(offset, offset + cell.bytes.length).toString("hex")}`;
                  }
                  offset += cell.bytes.length;
                }
              }
              note(
                entry.name,
                `native re-serialising every cell differs at byte ${at} (${full?.length} vs ${buf.length} bytes; ${where})`,
              );
            }
            // TypeScript side of the same checks.
            if (!patchDbTableCells(parsedTs!, []).equals(buf)) note(entry.name, "ts rewrite without patches differs");
            const tsFull = rewriteDbTableRows(
              parsedTs!,
              parsedTs!.rows.map((row) => row.cells.map((cell) => ({ fields: cell.fields }))),
            );
            if (!tsFull.equals(buf)) note(entry.name, "ts re-serialising every cell differs");
          }
        } finally {
          await session.close();
        }
      }
      console.log(
        `[fidelity] db tables=${stats.tables} locs=${stats.locs} rows=${stats.rows} cells=${stats.cells} ` +
          `rejectedByBoth=${stats.rejectedByBoth} skippedNonTable=${stats.skippedNonTable} mismatches=${mismatches.length} ms=${Date.now() - started}`,
      );
      if (stats.rejectedByBoth > 0)
        console.log(`[fidelity] rejected (identical messages): ${JSON.stringify(rejected).slice(0, 1500)}`);
      if (mismatches.length > 0) console.log(`[fidelity] mismatches:\n${mismatches.slice(0, 30).join("\n")}`);
      expect(stats.tables).toBeGreaterThan(0);
      expect(mismatches).toEqual([]);
    },
    60 * 60 * 1000,
  );
});
