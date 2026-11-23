// Opt-in real-data fidelity for the native XML checker. WHMM_FIDELITY=1. Read-only against game/workshop folders.
//   (a) every xml-ish file in the vanilla packs: JS reference vs native
//   (b) the profiling harness's mods through findPackTableReferencesOptimized, native vs JS, deep-compared
import * as fs from "node:fs";
import * as path from "node:path";
import * as util from "node:util";
import { describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { diffXmlCheckResults } from "../helpers/xmlCheckDiff";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";
import {
  computeXmlCheckJs,
  packFileAnalysisErrors,
  xmlCheckKindForName,
  type XmlCheckResult,
} from "../../src/modCompat/fileSyntaxChecks";
import { emptyAllCompatDataCollections } from "../../src/modCompat/packFileCompatManager";
import { findPackTableReferencesOptimized } from "../../src/modCompat/missingDBTableReferences";
import { findMissingFileReferences } from "../../src/modCompat/fileToFileReferences";
import { loadCompatPacks, GAME_DIR } from "../helpers/compatPacks";
import { findPackTableReferencesOptimizedReference } from "../helpers/missingRefsReference";

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(GAME_DIR) && !!getNativeBinding();
const say = (line: string) => process.stdout.write(`${line}\n`);

// Same decoding as readPack's xml handling (packFileSerializer.ts readScripts branch).
const decodeXml = (buffer: Buffer) =>
  buffer.subarray(0, 2).toString("hex") == "fffe" ? buffer.subarray(2).toString("utf16le") : buffer.toString("utf8");

const isXmlish = (name: string) => {
  const lastDot = name.lastIndexOf(".");
  if (lastDot === -1) return false;
  return [".xml", ".variantmeshdefinition", ".wsmodel"].includes(name.substring(lastDot)) || name.endsWith(".xml.material");
};

describe.skipIf(!enabled)("native XML checks on real data", () => {
  it(
    "(a) vanilla xml files: JS vs native",
    async () => {
      const dataDir = path.join(GAME_DIR, "data");
      const manifest = fs.readFileSync(path.join(dataDir, "manifest.txt"), "utf8");
      const names = [
        ...new Set(
          manifest
            .split("\n")
            .map((l) => l.match(/([^\s]+)/)?.[1])
            .filter((n): n is string => !!n && n.endsWith(".pack")),
        ),
      ].filter((n) => fs.existsSync(path.join(dataDir, n)));
      const binding = getNativeBinding()!;
      let files = 0;
      let chars = 0;
      let jsMs = 0;
      let nativeMs = 0;
      const verdicts = { values: 0, error: 0, none: 0, fallback: 0 };
      const mismatches: string[] = [];
      for (const name of names) {
        const packPath = path.join(dataDir, name);
        const pack = readPackIndex(packPath, { game: "wh3" });
        const items: { kind: ReturnType<typeof xmlCheckKindForName>; text: string; name: string }[] = [];
        for (const entry of pack.entries) {
          if (!isXmlish(entry.name)) continue;
          const text = decodeXml(await readPayload(pack, entry, { game: "wh3" }));
          if (!text) continue; // appendToFileChecksRegistry ignores empty text
          items.push({ kind: xmlCheckKindForName(entry.name), text, name: `${name}:${entry.name}` });
        }
        if (items.length === 0) continue;
        let t = performance.now();
        const js = items.map((i) => computeXmlCheckJs(i.kind, i.text));
        jsMs += performance.now() - t;
        t = performance.now();
        const native = binding.checkXmlFiles(items.map((i) => ({ kind: i.kind, text: i.text }))) as XmlCheckResult[];
        nativeMs += performance.now() - t;
        items.forEach((item, i) => {
          files++;
          chars += item.text.length;
          const r = native[i];
          if (r.fallback) verdicts.fallback++;
          else if (r.values) verdicts.values++;
          else if (r.error) verdicts.error++;
          else verdicts.none++;
          const diff = diffXmlCheckResults(js[i], r);
          if (diff) mismatches.push(`${item.name}: ${diff}`);
        });
      }
      say(
        `[fidelity a] packs=${names.length} files=${files} chars=${(chars / 1e6).toFixed(1)}M mismatches=${mismatches.length} ` +
          `verdicts=${JSON.stringify(verdicts)} js=${jsMs.toFixed(0)}ms native=${nativeMs.toFixed(0)}ms`,
      );
      expect(mismatches.slice(0, 20)).toEqual([]);
    },
    1_800_000,
  );

  it(
    "(b) findPackTableReferencesOptimized on the profiling mods: native vs JS",
    async () => {
      const loaded = await loadCompatPacks(say);
      const { packsData, restoreText } = loaded;
      const logs: string[] = [];
      vi.spyOn(console, "log").mockImplementation((...args: unknown[]) => void logs.push(util.format(...args)));
      vi.spyOn(console, "time").mockImplementation(() => undefined);
      vi.spyOn(console, "timeEnd").mockImplementation(() => undefined);
      const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);

      const run = (mode: "off" | "on") => {
        restoreText();
        emptyAllCompatDataCollections();
        logs.length = 0;
        const start = performance.now();
        const refs =
          mode === "off"
            ? findPackTableReferencesOptimizedReference(packsData)
            : findPackTableReferencesOptimized(packsData);
        const ms = performance.now() - start;
        return {
          ms,
          refs: structuredClone(refs),
          errors: structuredClone(packFileAnalysisErrors),
          fileRefs: structuredClone(findMissingFileReferences(packsData)),
          logs: [...logs],
        };
      };
      try {
        const js1 = run("off");
        const nat1 = run("on");
        const js2 = run("off");
        const nat2 = run("on");
        const errorFiles = Object.values(js1.errors).reduce((n, f) => n + Object.keys(f).length, 0);
        const refCount = Object.values(js1.fileRefs).reduce(
          (n, f) => n + Object.values(f).reduce((m, r) => m + r.length, 0),
          0,
        );
        say(
          `[fidelity b] mods=${loaded.modPaths.length} files with xml errors=${errorFiles} missing file refs=${refCount} ` +
            `log lines=${js1.logs.length} warnings=${warn.mock.calls.length}`,
        );
        say(
          `[fidelity b] findPackTableReferencesOptimized ms: js ${js1.ms.toFixed(0)} / ${js2.ms.toFixed(0)}; ` +
            `native ${nat1.ms.toFixed(0)} / ${nat2.ms.toFixed(0)}`,
        );
        expect(nat1.errors).toEqual(js1.errors);
        expect(nat1.fileRefs).toEqual(js1.fileRefs);
        expect(nat1.refs).toEqual(js1.refs);
        expect(nat1.logs).toEqual(js1.logs);
        expect(nat2.errors).toEqual(js2.errors);
        expect(nat2.fileRefs).toEqual(js2.fileRefs);
        expect(warn).not.toHaveBeenCalled();
      } finally {
        vi.restoreAllMocks();
      }
    },
    1_800_000,
  );
});
