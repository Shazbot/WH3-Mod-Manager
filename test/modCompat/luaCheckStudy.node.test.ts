// Opt-in verdict study (S1a): luaparse 5.2 (the current TS compat check) vs the Rust full_moon checker over every
// `.lua` file in the vanilla packs and the Workshop mods. WHMM_FIDELITY=1. Read-only against game/workshop folders.
// It asserts nothing about mismatches (it is a study); it fails only on crashes / a missing binding.
// Env: WHMM_GAME_DATA (default <game>\data), WHMM_WORKSHOP_DIR, WHMM_LUA_STUDY_OUT (default %TEMP%\whmm-lua-study).
// Output: lua-study.json + lua-study.md in the output dir.
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as parser from "luaparse";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { readPackIndex, readPayload } from "../../src/packCore/packFile";

const env = process.env;
const GAME_DIR = env.WHMM_GAME_DIR ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
const DATA_DIR = env.WHMM_GAME_DATA ?? path.join(GAME_DIR, "data");
const WORKSHOP_DIR = env.WHMM_WORKSHOP_DIR ?? "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
const OUT_DIR = env.WHMM_LUA_STUDY_OUT ?? path.join(os.tmpdir(), "whmm-lua-study");
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(DATA_DIR) && !!getNativeBinding();
const say = (line: string) => process.stdout.write(`${line}\n`);

type Verdict = { ok: true } | { ok: false; line: number; col: number; message: string };

const runLuaparse = (text: string): Verdict => {
  try {
    parser.parse(text, { luaVersion: "5.2" });
    return { ok: true };
  } catch (e) {
    const err = e as { message?: string; line?: number; column?: number };
    return { ok: false, line: err.line ?? 0, col: err.column ?? 0, message: String(err.message ?? e) };
  }
};

const excerpt = (text: string, line: number): string => {
  const lines = text.split(/\r\n|\n\r|\r|\n/);
  const from = Math.max(1, line - 3);
  const to = Math.min(lines.length, line + 3);
  const out: string[] = [];
  for (let n = from; n <= to; n++) {
    const l = lines[n - 1] ?? "";
    out.push(`${n === line ? ">" : " "}${String(n).padStart(6)} | ${l.length > 220 ? `${l.slice(0, 220)}...` : l}`);
  }
  return out.join("\n");
};

/** Heuristic cause label for a verdict mismatch; refine by reading the excerpts. */
const classify = (text: string, lp: Verdict, rs: Verdict): string => {
  const bad = lp.ok ? rs : lp;
  if (bad.ok) return "n/a";
  const lines = text.split(/\r\n|\n\r|\r|\n/);
  const around = lines.slice(Math.max(0, bad.line - 2), bad.line + 1).join("\n");
  if (text.charCodeAt(0) === 0xfeff) return "BOM";
  if (/\\u\{/.test(around)) return "string escape \\u{}";
  if (/\\x[0-9a-fA-F]/.test(around) || /\\z/.test(around)) return "string escape \\x / \\z";
  if (/\\[^\n\r\\'"abfnrtvxz0-9]/.test(around)) return "string escape (unknown)";
  if (/\bgoto\b|::/.test(around)) return "goto / labels";
  if (/<(const|close)>/.test(around)) return "5.4 attribs";
  if (/[^/]\/\/[^/]/.test(around)) return "5.3 integer division //";
  if (/<<|>>|[^&]&[^&]|\|/.test(around)) return "5.3 bitwise operators";
  if (/\b0[xX][0-9a-fA-F]*[.pP]/.test(around)) return "hex float literal";
  if (/\d[eE]?[+-]?\d*[a-zA-Z_]/.test(around)) return "numeric literal";
  if (/\[=*\[|\]=*\]/.test(around)) return "long strings / comments";
  if (/--/.test(around)) return "comments";
  return "other (inspect)";
};

describe.skipIf(!enabled)("Lua syntax check verdict study: luaparse 5.2 vs full_moon", () => {
  it(
    "every .lua in vanilla packs and workshop mods",
    async () => {
      const binding = getNativeBinding()!;
      const manifest = fs.readFileSync(path.join(DATA_DIR, "manifest.txt"), "utf8");
      const vanilla = [
        ...new Set(
          manifest
            .split("\n")
            .map((l) => l.match(/([^\s]+)/)?.[1])
            .filter((n): n is string => !!n && n.endsWith(".pack")),
        ),
      ]
        .map((n) => path.join(DATA_DIR, n))
        .filter((p) => fs.existsSync(p));
      const workshop: string[] = [];
      if (fs.existsSync(WORKSHOP_DIR)) {
        for (const dir of fs.readdirSync(WORKSHOP_DIR)) {
          const full = path.join(WORKSHOP_DIR, dir);
          try {
            for (const f of fs.readdirSync(full)) if (f.endsWith(".pack")) workshop.push(path.join(full, f));
          } catch {
            // not a directory
          }
        }
      }
      const packs = [...vanilla.map((p) => ({ p, src: "vanilla" })), ...workshop.map((p) => ({ p, src: "workshop" }))];
      say(`[lua study] vanilla packs=${vanilla.length} workshop packs=${workshop.length}`);

      const seen = new Map<string, { count: number; examples: string[]; index: number }>();
      const stats = {
        packs: 0,
        unreadablePacks: [] as string[],
        files: 0,
        emptyFiles: 0,
        unique: 0,
        luaparse: { valid: 0, invalid: 0, ms: 0 },
        rust: { valid: 0, invalid: 0, ms: 0 },
        filesValidBoth: 0,
      };
      type Rec = {
        id: number;
        examples: string[];
        count: number;
        lp: Verdict;
        rs: Verdict;
        cause?: string;
        excerpt?: string;
      };
      const mismatches: Rec[] = [];
      const bothInvalid: Rec[] = [];
      const corpus: string[] = [];
      let nextId = 0;
      // Per-unique-text counters weighted by file occurrence are derived at the end from `count`.
      const verdictByHash = new Map<string, Rec>();

      for (const { p, src } of packs) {
        const label = `${src}:${path.basename(path.dirname(p)) === "data" ? "" : `${path.basename(path.dirname(p))}/`}${path.basename(p)}`;
        let pack;
        try {
          pack = readPackIndex(p, { game: "wh3" });
        } catch (e) {
          stats.unreadablePacks.push(`${label}: ${(e as Error).message}`);
          continue;
        }
        stats.packs++;
        const fresh: { hash: string; text: string; example: string }[] = [];
        for (const entry of pack.entries) {
          const name = entry.name;
          const dot = name.lastIndexOf(".");
          if (dot === -1 || name.substring(dot) !== ".lua") continue;
          let text: string;
          try {
            // Same decoding as readPack's readScripts branch: plain UTF-8, BOM kept as U+FEFF.
            text = (await readPayload(pack, entry, { game: "wh3" })).toString("utf8");
          } catch (e) {
            stats.unreadablePacks.push(`${label}:${name}: ${(e as Error).message}`);
            continue;
          }
          stats.files++;
          if (!text) {
            stats.emptyFiles++; // appendScriptToFileChecksRegistry ignores empty text
            continue;
          }
          const hash = crypto.createHash("sha256").update(text).digest("hex");
          const example = `${label}:${name}`;
          const known = seen.get(hash);
          if (known) {
            known.count++;
            if (known.examples.length < 3) known.examples.push(example);
            continue;
          }
          seen.set(hash, { count: 1, examples: [example], index: nextId++ });
          fresh.push({ hash, text, example });
        }
        if (fresh.length === 0) continue;
        for (const f of fresh) corpus.push(f.text);
        let t = performance.now();
        const lps = fresh.map((f) => runLuaparse(f.text));
        stats.luaparse.ms += performance.now() - t;
        t = performance.now();
        const rss = binding.checkLuaFiles(fresh.map((f) => f.text)) as Verdict[];
        stats.rust.ms += performance.now() - t;
        fresh.forEach((f, i) => {
          const lp = lps[i];
          const rs = rss[i];
          stats.unique++;
          const info = seen.get(f.hash)!;
          const rec: Rec = { id: info.index, examples: info.examples, count: 1, lp, rs };
          if (lp.ok) stats.luaparse.valid++;
          else stats.luaparse.invalid++;
          if (rs.ok) stats.rust.valid++;
          else stats.rust.invalid++;
          if (lp.ok !== rs.ok) {
            rec.cause = classify(f.text, lp, rs);
            const bad = lp.ok ? rs : lp;
            if (!bad.ok) rec.excerpt = excerpt(f.text, bad.line);
            mismatches.push(rec);
          } else if (!lp.ok && !rs.ok) {
            rec.excerpt = excerpt(f.text, lp.line);
            bothInvalid.push(rec);
          }
          verdictByHash.set(f.hash, rec);
        });
        say(`[lua study] ${label}: +${fresh.length} unique (total unique ${stats.unique})`);
      }

      // Occurrence counts are only final now.
      for (const [hash, info] of seen) {
        const rec = verdictByHash.get(hash);
        if (rec) {
          rec.count = info.count;
          rec.examples = info.examples;
        }
      }
      const fileWeighted = { luaparseInvalid: 0, rustInvalid: 0, mismatchFiles: 0 };
      for (const rec of verdictByHash.values()) {
        if (!rec.lp.ok) fileWeighted.luaparseInvalid += rec.count;
        if (!rec.rs.ok) fileWeighted.rustInvalid += rec.count;
        if (rec.lp.ok !== rec.rs.ok) fileWeighted.mismatchFiles += rec.count;
      }

      // Warm timing over the whole unique corpus in one batch (the per-pack batches above include pool start-up).
      const corpusChars = corpus.reduce((n, t) => n + t.length, 0);
      const timing: Record<string, number> = { corpusFiles: corpus.length, corpusMChars: corpusChars / 1e6 };
      for (const round of [1, 2, 3]) {
        const t0 = performance.now();
        binding.checkLuaFiles(corpus);
        timing[`rustBatchMs${round}`] = performance.now() - t0;
      }
      const t1 = performance.now();
      for (const t of corpus) runLuaparse(t);
      timing.luaparseSerialMs = performance.now() - t1;
      say(`[lua study] timing ${JSON.stringify(timing)}`);

      const lineEqual = bothInvalid.filter((r) => !r.lp.ok && !r.rs.ok && r.lp.line === r.rs.line);
      const lineDelta = new Map<number, number>();
      for (const r of bothInvalid) {
        if (!r.lp.ok && !r.rs.ok) lineDelta.set(r.rs.line - r.lp.line, (lineDelta.get(r.rs.line - r.lp.line) ?? 0) + 1);
      }
      const colEqual = lineEqual.filter((r) => !r.lp.ok && !r.rs.ok && r.lp.col === r.rs.col).length;
      const causes = new Map<string, Rec[]>();
      for (const m of mismatches) causes.set(m.cause!, [...(causes.get(m.cause!) ?? []), m]);
      const sample: Rec[] = [];
      const step = Math.max(1, Math.floor(bothInvalid.length / 30));
      for (let i = 0; i < bothInvalid.length && sample.length < 30; i += step) sample.push(bothInvalid[i]);

      const report = {
        generated: new Date().toISOString(),
        sources: { DATA_DIR, WORKSHOP_DIR },
        stats: { ...stats, fileWeighted },
        timing,
        bothInvalid: {
          count: bothInvalid.length,
          lineEqual: lineEqual.length,
          lineDiffers: bothInvalid.length - lineEqual.length,
          colEqualWhenLineEqual: colEqual,
          lineDeltaRustMinusLuaparse: Object.fromEntries([...lineDelta].sort((a, b) => a[0] - b[0])),
        },
        mismatchCauses: Object.fromEntries([...causes].map(([k, v]) => [k, v.length])),
        mismatches,
        bothInvalidAll: bothInvalid.map((r) => ({ examples: r.examples, count: r.count, lp: r.lp, rs: r.rs })),
      };
      fs.mkdirSync(OUT_DIR, { recursive: true });
      fs.writeFileSync(path.join(OUT_DIR, "lua-study.json"), JSON.stringify(report, null, 1));

      const fmt = (v: Verdict) =>
        v.ok ? "valid" : `\`[${v.line}:${v.col}]\` ${v.message.replace(/^\[\d+:\d+\]\s*/, "")}`;
      const md: string[] = [];
      md.push("# Lua syntax check verdict study (luaparse 5.2 vs full_moon 3.0.0 lua52)", "");
      md.push(`- packs read: ${stats.packs} (unreadable: ${stats.unreadablePacks.length})`);
      md.push(`- .lua files: ${stats.files} (empty, ignored: ${stats.emptyFiles}); unique texts: ${stats.unique}`);
      md.push(
        `- luaparse: ${stats.luaparse.valid} valid / ${stats.luaparse.invalid} invalid unique texts, ${stats.luaparse.ms.toFixed(0)} ms`,
      );
      md.push(
        `- rust (parallel batch per pack): ${stats.rust.valid} valid / ${stats.rust.invalid} invalid, ${stats.rust.ms.toFixed(0)} ms`,
      );
      md.push(
        `- file-weighted: luaparse invalid ${fileWeighted.luaparseInvalid}, rust invalid ${fileWeighted.rustInvalid}, mismatch files ${fileWeighted.mismatchFiles}`,
      );
      md.push(`- verdict mismatches (unique texts): ${mismatches.length}`, "");
      md.push("## Mismatch causes", "");
      for (const [k, v] of causes) md.push(`- ${k}: ${v.length}`);
      md.push("", "## Verdict mismatches", "");
      for (const m of mismatches) {
        md.push(`### #${m.id} [${m.cause}] x${m.count}  ${m.examples.join("  |  ")}`);
        md.push(`- luaparse: ${fmt(m.lp)}`, `- rust: ${fmt(m.rs)}`, "```", m.excerpt ?? "", "```", "");
      }
      md.push("## Both invalid", "");
      md.push(
        `- count ${bothInvalid.length}; same line ${lineEqual.length} (same col too: ${colEqual}); line differs ${bothInvalid.length - lineEqual.length}`,
      );
      md.push(`- line delta (rust - luaparse): ${JSON.stringify(report.bothInvalid.lineDeltaRustMinusLuaparse)}`, "");
      for (const r of sample) {
        md.push(`- ${r.examples[0]}\n  - luaparse: ${fmt(r.lp)}\n  - rust: ${fmt(r.rs)}`);
      }
      if (stats.unreadablePacks.length) md.push("", "## Unreadable", "", ...stats.unreadablePacks.map((u) => `- ${u}`));
      fs.writeFileSync(path.join(OUT_DIR, "lua-study.md"), md.join("\n"));

      say(
        `[lua study] files=${stats.files} unique=${stats.unique} luaparse=${JSON.stringify(stats.luaparse)} rust=${JSON.stringify(stats.rust)}`,
      );
      say(
        `[lua study] mismatches=${mismatches.length} causes=${JSON.stringify(report.mismatchCauses)} bothInvalid=${JSON.stringify(report.bothInvalid)}`,
      );
      say(`[lua study] report: ${OUT_DIR}`);
      expect(stats.files).toBeGreaterThan(0);
    },
    3 * 60 * 60 * 1000,
  );
});
