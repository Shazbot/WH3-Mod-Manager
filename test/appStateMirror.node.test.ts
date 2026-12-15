import { readdirSync, readFileSync, statSync } from "node:fs";
import * as path from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import {
  applyAppStateDelta,
  applyAppStateDeltaJson,
  getAppStateMirrorVersion,
  MIRRORED_KEYS,
  resetAppStateMirrorVersionForTest,
  setAppStateMirrorForTest,
  subscribeAppStateMirror,
} from "../src/appStateMirror";

const srcDir = path.resolve(__dirname, "../src");

/** The mirrored field names, read from `MirroredAppData` in appData.ts so a field added there is guarded at once. */
const mirroredKeys = (): string[] => {
  const text = readFileSync(path.join(srcDir, "appData.ts"), "utf8");
  const body = /export interface MirroredAppData \{([\s\S]*?)\n\}/.exec(text)?.[1] ?? "";
  return [...body.matchAll(/^\s{2}(\w+)\??:/gm)].map((match) => match[1]);
};

const sourceFiles = (dir: string): string[] =>
  readdirSync(dir).flatMap((entry) => {
    const full = path.join(dir, entry);
    return statSync(full).isDirectory() ? sourceFiles(full) : /\.(ts|tsx)$/.test(entry) ? [full] : [];
  });

describe("appData mirror", () => {
  beforeEach(() => {
    resetAppStateMirrorVersionForTest();
    setAppStateMirrorForTest({ startArgs: [], isAdmin: false, canCreateSymbolicLinks: false, isWH3Running: false });
  });

  it("applies the snapshot and newer deltas", () => {
    expect(applyAppStateDelta({ version: 1, changes: { isAdmin: true, startArgs: ["-nogpu"] } })).toBe(true);
    expect(appData.isAdmin).toBe(true);
    expect(appData.startArgs).toEqual(["-nogpu"]);
    expect(applyAppStateDeltaJson('{"version":2,"changes":{"isWH3Running":true}}')).toBe(true);
    expect(appData.isWH3Running).toBe(true);
    expect(appData.isAdmin).toBe(true);
    expect(getAppStateMirrorVersion()).toBe(2);
  });

  it("ignores a delta that is not newer, so a late event cannot roll state back", () => {
    applyAppStateDelta({ version: 5, changes: { isWH3Running: true } });
    expect(applyAppStateDelta({ version: 5, changes: { isWH3Running: false } })).toBe(false);
    expect(applyAppStateDelta({ version: 4, changes: { isWH3Running: false } })).toBe(false);
    expect(appData.isWH3Running).toBe(true);
  });

  it("tells listeners what changed and what the fields were before", () => {
    const listener = vi.fn();
    const off = subscribeAppStateMirror(listener);
    applyAppStateDelta({ version: 1, changes: { isWH3Running: true } });
    expect(listener).toHaveBeenCalledWith({ isWH3Running: true }, expect.objectContaining({ isWH3Running: false }));
    off();
    applyAppStateDelta({ version: 2, changes: { isWH3Running: false } });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("keeps working when a listener throws, and skips unknown fields", () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const off = subscribeAppStateMirror(() => {
      throw new Error("boom");
    });
    applyAppStateDelta({ version: 1, changes: { isAdmin: true, bogus: 1 } as never });
    off();
    expect(appData.isAdmin).toBe(true);
    expect(error).toHaveBeenCalled();
    expect(warn).toHaveBeenCalledWith(expect.stringContaining("bogus"));
    error.mockRestore();
    warn.mockRestore();
  });

  it("is the only writer of the mirrored fields (stray-write guard over src/)", { timeout: 60_000 }, () => {
    const keys = mirroredKeys();
    expect([...keys].sort()).toEqual([...MIRRORED_KEYS].sort());
    const mirror = path.join(srcDir, "appStateMirror.ts");
    const offenders: string[] = [];
    for (const file of sourceFiles(srcDir)) {
      if (file === mirror) continue;
      const lines = readFileSync(file, "utf8").split(/\r?\n/);
      lines.forEach((line, index) => {
        for (const key of keys) {
          const write = new RegExp(
            `\\bappData\\.${key}\\b\\s*(=[^=]|\\+=|-=|\\+\\+|--)|\\bappData\\.${key}\\.(push|splice|pop|shift|unshift|length\\s*=)`,
          );
          if (write.test(line)) offenders.push(`${path.relative(srcDir, file)}:${index + 1}: ${line.trim()}`);
        }
        if (/Object\.assign\(\s*appData\b/.test(line))
          offenders.push(`${path.relative(srcDir, file)}:${index + 1}: ${line.trim()}`);
      });
    }
    expect(offenders).toEqual([]);
  });

  it("a result that overtook an event never loses the event's fields (changes_since), and the late event is dropped", () => {
    // Rust: version 2 changed `isAdmin`, version 3 changed `isWH3Running`. A command result carries everything after the
    // mirror's version 1 (both fields, version 3) and arrives before the event of version 2.
    applyAppStateDelta({ version: 1, changes: { isAdmin: false, isWH3Running: false } });
    expect(applyAppStateDelta({ version: 3, changes: { isAdmin: true, isWH3Running: true } })).toBe(true);
    expect(applyAppStateDelta({ version: 2, changes: { isAdmin: true } })).toBe(false);
    expect(applyAppStateDelta({ version: 3, changes: { isWH3Running: true } })).toBe(false);
    expect(appData.isAdmin).toBe(true);
    expect(appData.isWH3Running).toBe(true);
    // The next event applies normally.
    expect(applyAppStateDelta({ version: 4, changes: { isAdmin: false } })).toBe(true);
    expect(appData.isAdmin).toBe(false);
    expect(appData.isWH3Running).toBe(true);
  });

  it("without the catch-up an overtaking delta WOULD lose the older event (why results carry changes_since)", () => {
    applyAppStateDelta({ version: 1, changes: { isAdmin: false, isWH3Running: false } });
    // A result with only its own field overtakes the event that changed the other one: that event is then dropped.
    applyAppStateDelta({ version: 3, changes: { isWH3Running: true } });
    applyAppStateDelta({ version: 2, changes: { isAdmin: true } });
    expect(appData.isAdmin).toBe(false);
  });

  it("maps a Rust null to an undefined optional field", () => {
    applyAppStateDelta({ version: 1, changes: { currentLanguage: null as never } });
    expect(appData.currentLanguage).toBeUndefined();
  });

  it("the guard really catches a write (self test of the pattern)", () => {
    const write = /\bappData\.isAdmin\b\s*(=[^=]|\+=|-=|\+\+|--)/;
    expect(write.test("  appData.isAdmin = true;")).toBe(true);
    expect(write.test("  if (appData.isAdmin === true) {")).toBe(false);
  });
});
