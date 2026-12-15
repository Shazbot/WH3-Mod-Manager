// Rome 2 DB tables through both readers (the Rust `pack_open`/`pack_view` and the TypeScript pack reader), read-only.
// Gated: WHMM_FIDELITY=1 and WHMM_ROME2_DIR set to the game folder (no default; skipped when it is missing).
// Every DB table of every `data\*.pack` is classified in both readers, the two are cross-tabulated, a sample of the
// complete tables is compared value for value, and the entries of the unsupported tables are copied (a few MB at
// most) into a temp pack to check that a save of another file keeps their bytes. Results go to
// `<tmp>/rome2/rome2_tables.log`; nothing under WHMM_ROME2_DIR is written.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import appData from "../src/appData";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { findUnsupportedFieldType, readDbTablePreamble } from "../src/packCore";
import {
  getPackViewData,
  readDBPackedFilesFromIndex,
  readPack,
  readPackedFileBuffersFromIndex,
  writePack,
} from "../src/packFileSerializer";
import { DBNameToDBVersions, getSchemaFilePath, getSchemaForGame } from "../src/schema";
import { parseDBTablePath, resolveParsedDBVersion } from "../src/utility/packFileHelpers";
import { writableAppData } from "./helpers/writableAppData";

const env = process.env;
const gameDir = env.WHMM_ROME2_DIR;
const dataDir = gameDir ? path.join(gameDir, "data") : "";
const enabled = !!getNativeBinding() && env.WHMM_FIDELITY === "1" && !!gameDir && fs.existsSync(dataDir);
const logDir = path.join(os.tmpdir(), "rome2");
const logPath = path.join(logDir, "rome2_tables.log");
const log = (line: string) => fs.appendFileSync(logPath, `${line}\n`);

const quiet = async <T>(fn: () => Promise<T>): Promise<T> => {
  const original = console.log;
  console.log = () => undefined;
  try {
    return await fn();
  } finally {
    console.log = original;
  }
};

const wire = (value: unknown): unknown =>
  JSON.parse(
    JSON.stringify(value, (_key, v) =>
      v && typeof v === "object" && v.type === "Buffer" && Array.isArray(v.data) ? v.data : v,
    ) ?? "null",
  );

const firstDiff = (a: unknown, b: unknown, at = ""): string | undefined => {
  if (JSON.stringify(a) === JSON.stringify(b)) return undefined;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return `${at}.length ts=${a.length} rust=${b.length}`;
    for (let i = 0; i < a.length; i++) {
      const d = firstDiff(a[i], b[i], `${at}[${i}]`);
      if (d) return d;
    }
  }
  if (a && b && typeof a === "object" && typeof b === "object") {
    for (const key of new Set([...Object.keys(a), ...Object.keys(b)])) {
      const d = firstDiff((a as never)[key], (b as never)[key], `${at}.${key}`);
      if (d) return d;
    }
  }
  return `${at} ts=${JSON.stringify(a)?.slice(0, 100)} rust=${JSON.stringify(b)?.slice(0, 100)}`;
};

type Status = "complete" | "unsupported" | "noVersion" | "noSchema" | "partial";
const bump = <K>(map: Map<K, number>, key: K) => map.set(key, (map.get(key) ?? 0) + 1);

describe.skipIf(!enabled)("Rome 2 tables in both readers", () => {
  it(
    "classifies every DB table, compares a sample and keeps unsupported entries on save",
    { timeout: 3_600_000 },
    async () => {
      fs.mkdirSync(logDir, { recursive: true });
      fs.writeFileSync(logPath, "");
      writableAppData().currentGame = "rome2";
      await getSchemaForGame("rome2");
      const schemaPath = getSchemaFilePath("rome2");
      const versionsByTable = DBNameToDBVersions.rome2;
      const backend = createNativeBackend(
        () => undefined,
        () => undefined,
      );
      const rust = async (name: string, args: object) =>
        JSON.parse(await backend.command(name, JSON.stringify(args), null));

      const tsStatuses = new Map<string, number>();
      const rustStatuses = new Map<string, number>();
      const cross = new Map<string, number>();
      const rustErrors = new Map<string, number>();
      const tsReasons = new Map<string, number>();
      const occurrences: string[] = [];
      const disagreements: string[] = [];
      const sampleDiffs: string[] = [];
      let sampled = 0;
      let sampleExact = 0;
      let total = 0;
      const unsupportedEntries: { pack: string; name: string; size: number }[] = [];

      const packs = fs
        .readdirSync(dataDir)
        .filter((name) => name.toLowerCase().endsWith(".pack"))
        .sort();
      log(`packs: ${packs.length}`);
      for (const packName of packs) {
        const packPath = path.join(dataDir, packName);
        const index = await quiet(() => readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true }));
        const opened = await rust("pack_open", { path: packPath, game: "rome2" });
        expect(opened.tables, `${packName}: file list`).toEqual(index.packedFiles.map((file) => file.name));
        const tables = index.packedFiles.filter((file) => !file.name.endsWith(".loc") && parseDBTablePath(file.name));
        let counter = 0;
        for (const indexed of tables) {
          total++;
          counter++;
          const dbName = parseDBTablePath(indexed.name)!.dbName;
          // TypeScript: parse this one table, then classify
          const [parsed] = await quiet(() => readDBPackedFilesFromIndex(packPath, [indexed]));
          const raw = (
            await readPackedFileBuffersFromIndex({ path: packPath, packedFiles: [indexed] }, [indexed.name])
          ).get(indexed.name);
          let rowCount = -1;
          try {
            rowCount = raw ? readDbTablePreamble(raw).rowCount : -1;
          } catch {
            rowCount = -1;
          }
          const versions = versionsByTable[dbName];
          const resolved = versions ? resolveParsedDBVersion(parsed.version, versions) : undefined;
          let ts: Status;
          if (!versions) ts = "noSchema";
          else if (!resolved) ts = "noVersion";
          else if (findUnsupportedFieldType(resolved)) ts = "unsupported";
          else {
            const cells = parsed.schemaFields?.length ?? 0;
            ts = rowCount >= 0 && cells === rowCount * resolved.fields.length ? "complete" : "partial";
          }
          bump(tsStatuses, ts);
          if (ts !== "complete") bump(tsReasons, `${ts}${resolved ? ` ${dbName} v${resolved.version}` : ""}`);

          // Rust
          const view = await rust("pack_view", {
            path: packPath,
            game: "rome2",
            schemaPath,
            selector: { kind: "file", fileName: indexed.name },
          });
          const file = view?.packedFiles?.[indexed.name];
          let rs: Status;
          if (!view || !file) rs = versions ? "noVersion" : "noSchema";
          else if (!file.parseError) rs = "complete";
          else {
            const message = String(file.parseError);
            bump(rustErrors, message.replace(/\d+/g, "N"));
            rs = /Unsupported DB field type/.test(message)
              ? "unsupported"
              : /No supported schema version|No compatible unversioned/.test(message)
                ? "noVersion"
                : "partial";
          }
          bump(rustStatuses, rs);
          bump(cross, `ts=${ts} rust=${rs}`);
          if (ts !== rs && disagreements.length < 40)
            disagreements.push(
              `${packName} ${indexed.name} v${parsed.version}: ts=${ts} rust=${rs}${file?.parseError ? ` (${file.parseError})` : ""}`,
            );

          const special = [
            "battle_terrain_farms_tables",
            "sound_events_tables",
            "warscape_equipment_themes_tables",
            "models_building_tables",
          ].includes(dbName);
          if (special) {
            occurrences.push(
              `${packName} ${indexed.name} packedVersion=${parsed.version} rows=${rowCount} size=${indexed.file_size} ts=${ts} rust=${rs}`,
            );
            if (
              ts === "unsupported" ||
              rs === "unsupported" ||
              (dbName === "models_building_tables" && parsed.version === 3)
            ) {
              unsupportedEntries.push({ pack: packName, name: indexed.name, size: indexed.file_size });
            }
          }

          // a sample of the complete tables, value for value
          if (ts === "complete" && rs === "complete" && counter % 7 === 0) {
            sampled++;
            const tsView = await quiet(async () => getPackViewData({ ...index, packedFiles: [parsed] }, indexed.name));
            const diff = firstDiff(wire(tsView?.packedFiles?.[indexed.name]), wire(file));
            if (diff) {
              if (sampleDiffs.length < 20) sampleDiffs.push(`${packName} ${indexed.name}: ${diff}`);
            } else sampleExact++;
          }
        }
        await rust("pack_close", { path: packPath });
        log(`${packName}: ${tables.length} tables`);
      }

      const dump = (title: string, map: Map<string, number>) =>
        log(
          `${title}\n${[...map]
            .sort((a, b) => b[1] - a[1])
            .map(([k, v]) => `  ${v}\t${k}`)
            .join("\n")}`,
        );
      log(`total DB table files: ${total}`);
      dump("TS statuses", tsStatuses);
      dump("Rust statuses", rustStatuses);
      dump("cross-tab", cross);
      dump("Rust errors", rustErrors);
      dump("TS non-complete reasons", tsReasons);
      log(`sample compared: ${sampled}, exact: ${sampleExact}`);
      for (const line of sampleDiffs) log(`  DIFF ${line}`);
      log(`occurrences of the four versions:\n${occurrences.map((line) => `  ${line}`).join("\n")}`);
      log(`disagreements (first 40):\n${disagreements.map((line) => `  ${line}`).join("\n")}`);

      // byte preservation on real entries (copied into a temp pack, a few MB at most)
      const copyable = unsupportedEntries.filter((entry) => entry.size <= 3_000_000);
      if (copyable.length > 0) {
        const budget = copyable.slice(0, 8);
        const tmp = fs.mkdtempSync(path.join(logDir, "copy-"));
        const entries: { name: string; buffer: Buffer; file_size: number }[] = [];
        for (const entry of budget) {
          const pack = await quiet(() =>
            readPack(path.join(dataDir, entry.pack), { skipParsingTables: true, skipVanillaIndexCache: true }),
          );
          const buffer = (await readPackedFileBuffersFromIndex(pack, [entry.name])).get(entry.name)!;
          entries.push({ name: entry.name, buffer, file_size: buffer.length });
        }
        entries.push({ name: "script\\a.lua", buffer: Buffer.from("print(1)"), file_size: 8 });
        const temp = path.join(tmp, "copy.pack");
        await quiet(() =>
          writePack(
            entries.map((e) => ({ ...e })),
            temp,
          ),
        );
        await rust("pack_stage", {
          path: temp,
          game: "rome2",
          operations: [{ kind: "upsertText", name: "script\\a.lua", text: "print(2)" }],
        });
        const out = path.join(tmp, "out.pack");
        await rust("pack_save", { path: temp, game: "rome2", destination: out });
        const saved = await quiet(() => readPack(out, { skipParsingTables: true, skipVanillaIndexCache: true }));
        const savedBuffers = await readPackedFileBuffersFromIndex(
          saved,
          entries.map((e) => e.name),
        );
        let same = 0;
        for (const entry of entries.slice(0, -1)) if (savedBuffers.get(entry.name)?.equals(entry.buffer)) same++;
        log(
          `Rust save of another file: ${same}/${entries.length - 1} copied unsupported entries byte-identical (${budget.map((b) => b.name).join(", ")})`,
        );
        expect(same).toBe(entries.length - 1);
        fs.rmSync(tmp, { recursive: true, force: true });
      } else log("no small unsupported entries to copy");
      expect(total).toBeGreaterThan(0);
    },
  );
});

afterAll(() => undefined);
