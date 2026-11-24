// Opt-in real-data run of the native XML checker (S1b-3b: native-only, the JS reference is retired).
// WHMM_FIDELITY=1. Read-only against the game folder. Every xml-ish file in the vanilla packs goes through
// `checkXmlFiles`; it must not throw, and the verdict counts and time are printed.
import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import type { NativeXmlCheckResult } from "../../src/native/loader";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";
import { GAME_DIR } from "../helpers/compatPacks";

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(GAME_DIR) && !!getNativeBinding();
const say = (line: string) => process.stdout.write(`${line}\n`);

// Same decoding as the compat analysis of text files (UTF-16 with a BOM, otherwise UTF-8).
const decodeXml = (buffer: Buffer) =>
  buffer.subarray(0, 2).toString("hex") == "fffe" ? buffer.subarray(2).toString("utf16le") : buffer.toString("utf8");

const isXmlish = (name: string) => {
  const lastDot = name.lastIndexOf(".");
  if (lastDot === -1) return false;
  return [".xml", ".variantmeshdefinition", ".wsmodel"].includes(name.substring(lastDot)) || name.endsWith(".xml.material");
};
const xmlCheckKindForName = (name: string) =>
  name.endsWith(".variantmeshdefinition")
    ? "vmd"
    : name.endsWith(".wsmodel")
      ? "wsmodel"
      : name.endsWith(".xml.material")
        ? "material"
        : "xml";

describe.skipIf(!enabled)("native XML checks on real data", () => {
  it(
    "vanilla xml files through the native check",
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
      let nativeMs = 0;
      const verdicts = { values: 0, error: 0, none: 0 };
      for (const name of names) {
        const packPath = path.join(dataDir, name);
        const pack = readPackIndex(packPath, { game: "wh3" });
        const items: { kind: string; text: string; name: string }[] = [];
        for (const entry of pack.entries) {
          if (!isXmlish(entry.name)) continue;
          const text = decodeXml(await readPayload(pack, entry, { game: "wh3" }));
          if (!text) continue; // the compat analysis ignores empty text
          items.push({ kind: xmlCheckKindForName(entry.name), text, name: `${name}:${entry.name}` });
        }
        if (items.length === 0) continue;
        const t = performance.now();
        const native = binding.checkXmlFiles(items.map((i) => ({ kind: i.kind, text: i.text }))) as NativeXmlCheckResult[];
        nativeMs += performance.now() - t;
        items.forEach((item, i) => {
          files++;
          chars += item.text.length;
          const r = native[i];
          if (r.values) verdicts.values++;
          else if (r.error) verdicts.error++;
          else verdicts.none++;
        });
      }
      say(
        `[fidelity a] packs=${names.length} files=${files} chars=${(chars / 1e6).toFixed(1)}M ` +
          `verdicts=${JSON.stringify(verdicts)} native=${nativeMs.toFixed(0)}ms`,
      );
      expect(files).toBeGreaterThan(0);
    },
    1_800_000,
  );
});
