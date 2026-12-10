import { CLOCK_START as T0, DAY, cacheKeyHex as key, type CacheScenario, type CacheStep } from "./cacheScript";

const t = (days: number, extra = 0) => T0 + days * DAY + extra;

/** The scenarios of `workshopOptimizerCacheHousekeeping.node.test.ts`, as data (the "formats" and "startup" tests are separate). */
export const housekeepScenarios: CacheScenario[] = [
  {
    name: "removes entries whose source pack no longer exists, with its report",
    steps: [
      { op: "add", id: 1, name: "alive.pack" },
      { op: "add", id: 2, name: "gone.pack" },
      { op: "removeFile", area: "src", path: "gone.pack" },
      { op: "housekeep" },
      { op: "listEntries" },
      // The report of the removed entry is too young to be an orphan yet.
      { op: "listReportNames" },
      { at: t(1), op: "housekeep" },
      { op: "listReportNames" },
    ],
  },
  {
    name: "expires entries not used for 30 days",
    steps: [
      { op: "add", id: 1, name: "a.pack" },
      { at: t(29), op: "housekeep" },
      { op: "listEntries" },
      { at: t(31), op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  {
    name: "a use renews the 30 days",
    steps: [
      { op: "add", id: 1, name: "a.pack" },
      { at: t(25), op: "lookup", key: key(1) },
      { at: t(50), op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  {
    name: "never removes a pinned entry, even with a missing source or after expiry",
    steps: [
      { op: "add", id: 1, name: "pinned.pack" },
      { op: "add", id: 2, name: "other.pack" },
      { op: "removeFile", area: "src", path: "pinned.pack" },
      { at: t(40), op: "pin", key: key(1) },
      { op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  {
    name: "removes reports, host logs, failure markers and aliases that belong to nothing",
    steps: [
      { op: "add", id: 1, name: "alive.pack" },
      { op: "writeFile", area: "root", path: "logs/alive.pack.host.log", text: "log" },
      { op: "writeFile", area: "root", path: "logs/ghost.pack.host.log", text: "log" },
      { op: "writeFile", area: "root", path: "reports/ghost.pack.report.txt", text: "report" },
      { op: "recordFailure", key: key(7), message: "old failure", source: { name: "alive.pack", path: "$SRC/alive.pack" } },
      { op: "recordFailure", key: key(8), message: "gone source", source: { name: "ghost.pack", path: "$SRC/nowhere.pack" } },
      { op: "writeAlias", exact: key(100), narrow: key(1) },
      { op: "writeAlias", exact: key(101), narrow: key(555) },
      { op: "writeFile", area: "root", path: `entries/${key(9)}.pack`, text: "half" },
      { at: t(1), op: "housekeep" },
      { op: "lookupFailure", key: key(8) },
      { op: "lookupFailure", key: key(7) },
      { op: "resolveAlias", key: key(100) },
      { op: "resolveAlias", key: key(101) },
      // A failure marker of an existing source expires after 30 days too.
      { at: t(31), op: "housekeep" },
      { op: "lookupFailure", key: key(7) },
    ],
  },
  {
    name: "leaves young files alone: a job may be about to write their partner",
    steps: [
      { op: "writeFile", area: "root", path: `entries/${key(9)}.pack`, text: "arriving" },
      { op: "writeFile", area: "root", path: "reports/arriving.pack.report.txt", text: "report" },
      { op: "housekeep" },
    ],
  },
  {
    name: "skips an entry whose pack is still open (EBUSY) and removes it on the next run",
    steps: [
      { op: "add", id: 1, name: "busy.pack" },
      { op: "removeFile", area: "src", path: "busy.pack" },
      { op: "failRmOnce", suffix: `${key(1)}.pack`, code: "EBUSY" },
      { op: "housekeep" },
      { op: "listEntries" },
      { op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  {
    name: "still holds the per-source cap and the size budget",
    budgetBytes: 25,
    steps: [
      { op: "add", id: 1, name: "a.pack", bytes: 10 },
      { at: T0 + 1000, op: "add", id: 2, name: "a.pack", bytes: 10 },
      { at: T0 + 2000, op: "add", id: 3, name: "a.pack", bytes: 10 },
      { at: T0 + 3000, op: "add", id: 4, name: "b.pack", bytes: 10 },
      { op: "housekeep" },
      { op: "listEntries" },
      { op: "getInfo" },
    ],
  },
  {
    name: "prunes older entries for the same source across profiles",
    maxEntriesPerSource: 2,
    steps: [
      { op: "add", id: 1, name: "a.pack", profile: "old" },
      { at: T0 + 1000, op: "add", id: 2, name: "a.pack", profile: "new" },
      { op: "listEntries" },
      { op: "newCache" },
      { op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  aliasCap(),
  {
    name: "orphan half entries: meta without pack, young then old",
    steps: [
      { op: "add", id: 1, name: "a.pack" },
      { op: "removeFile", area: "root", path: `entries/${key(1)}.pack` },
      { at: T0 + 9 * 60 * 1000, op: "housekeep" },
      { op: "listEntries" },
      { at: T0 + 11 * 60 * 1000, op: "housekeep" },
      { op: "listEntries" },
    ],
  },
  {
    name: "grace boundaries: files exactly at and just over 10 minutes and 1 hour",
    steps: [
      { op: "writeFile", area: "root", path: `entries/${key(20)}.pack`, text: "x" },
      { op: "writeFile", area: "root", path: `entries/${key(21)}.json`, text: "{}" },
      { op: "writeFile", area: "root", path: "reports/edge.pack.report.txt", text: "r" },
      { op: "writeFile", area: "root", path: "reports/over.pack.report.txt", text: "r" },
      { op: "writeFile", area: "root", path: "logs/edge.pack.host.log", text: "r" },
      { op: "writeFile", area: "root", path: `aliases/${key(30)}.txt`, text: key(404) },
      { op: "writeFile", area: "root", path: `aliases/${key(31)}.txt`, text: key(404) },
      { op: "setMtime", area: "root", path: `entries/${key(20)}.pack`, mtimeMs: T0 - 10 * 60 * 1000 },
      { op: "setMtime", area: "root", path: `entries/${key(21)}.json`, mtimeMs: T0 - 10 * 60 * 1000 - 1 },
      { op: "setMtime", area: "root", path: "reports/edge.pack.report.txt", mtimeMs: T0 - 10 * 60 * 1000 },
      { op: "setMtime", area: "root", path: "reports/over.pack.report.txt", mtimeMs: T0 - 10 * 60 * 1000 - 1 },
      { op: "setMtime", area: "root", path: "logs/edge.pack.host.log", mtimeMs: T0 - 10 * 60 * 1000 },
      { op: "setMtime", area: "root", path: `aliases/${key(30)}.txt`, mtimeMs: T0 - 60 * 60 * 1000 },
      { op: "setMtime", area: "root", path: `aliases/${key(31)}.txt`, mtimeMs: T0 - 60 * 60 * 1000 - 1 },
      { op: "housekeep" },
    ],
  },
];

function aliasCap(): CacheScenario {
  const steps: CacheStep[] = [
    { op: "add", id: 1, name: "a.pack" },
    { op: "add", id: 2, name: "b.pack" },
    { at: t(20), op: "lookup", key: key(1) },
  ];
  for (let index = 0; index < 405; index++) {
    steps.push({ op: "writeAlias", exact: key(1000 + index), narrow: key(1) });
    steps.push({ op: "setMtime", area: "root", path: `aliases/${key(1000 + index)}.txt`, mtimeMs: t(20) - index * 1000 });
  }
  steps.push({ op: "writeAlias", exact: key(2000), narrow: key(2) });
  steps.push({ op: "setMtime", area: "root", path: `aliases/${key(2000)}.txt`, mtimeMs: t(20) });
  steps.push({ at: t(35), op: "housekeep" });
  steps.push({ op: "listEntries" });
  return { name: "keeps the newest 400 aliases and drops those of removed entries", steps };
}

const failure = (id: number, message = "boom") => ({ op: "recordFailure" as const, key: key(id), message });

export const cacheOpsScenarios: CacheScenario[] = [
  {
    name: "commit writes pack, meta in field order, report copy, read-only pack; lookup renews lastUsed",
    steps: [
      { op: "writeFile", area: "src", path: "host.report.txt", text: "host report text" },
      {
        op: "commit",
        key: key(1),
        sourceName: "Unit_One.pack",
        sourcePath: "$SRC/Unit_One.pack",
        profile: "wh3-visual-v1",
        bytes: 4096,
        hostVersion: "0.6.0+abc",
        outputVersion: 3,
        relevantConsumers: ["$SRC/consumer_a.pack", "$SRC/consumer_b.pack"],
        summary: { sourceBytes: 1000, outputBytes: 400, textureBytesSaved: 100, drawCallsEliminated: 12.4, mergedModelsGenerated: 3 },
        report: "$SRC/host.report.txt",
      },
      { at: t(0, 5000), op: "lookup", key: key(1) },
      { op: "listReportNames" },
      { op: "reportPathFor", name: "Unit_One.pack" },
      { op: "getInfo" },
    ],
  },
  {
    name: "commit without the host's optional fields",
    steps: [
      { op: "commit", key: key(2), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10 },
      { op: "lookup", key: key(2) },
    ],
  },
  {
    name: "commit twice in the same millisecond keeps the newer ahead",
    steps: [
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10 },
      { op: "commit", key: key(2), sourceName: "a.pack", sourcePath: "$SRC/A.PACK", profile: "p", bytes: 10 },
      { op: "listEntries" },
      { op: "unpinAll" },
      { op: "evict" },
      { op: "listEntries" },
    ],
  },
  {
    name: "commit over an existing key replaces the pack and clears the failure marker",
    steps: [
      failure(3, "earlier failure"),
      { op: "lookupFailure", key: key(3) },
      { op: "commit", key: key(3), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10, fill: 1 },
      { op: "lookupFailure", key: key(3) },
      { at: t(0, 1000), op: "commit", key: key(3), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 20, fill: 2 },
      { op: "lookup", key: key(3) },
    ],
  },
  {
    name: "lookup drops an entry whose pack size changed, with its failure marker, and ignores bad keys",
    steps: [
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10, unpinAfter: true },
      failure(1, "stale"),
      { op: "writeFile", area: "root", path: `entries/${key(1)}.pack`, text: "different size content" },
      { op: "lookup", key: key(1) },
      { op: "lookupFailure", key: key(1) },
      { op: "lookup", key: "NOT-A-KEY" },
      { op: "lookup", key: "abc" },
      { op: "lookup", key: key(99) },
      { op: "lookupFailure", key: "../escape" },
    ],
  },
  {
    name: "lookup rejects a meta file whose key differs, and a pack that is a directory",
    steps: [
      { op: "writeFile", area: "root", path: `entries/${key(5)}.json`, text: JSON.stringify({ key: key(6), size: 1, createdAt: 1, lastUsed: 1, sourceName: "x", sourcePath: "x", profile: "p" }) },
      { op: "writeFile", area: "root", path: `entries/${key(5)}.pack`, text: "x" },
      { op: "lookup", key: key(5) },
      { op: "writeFile", area: "root", path: `entries/${key(7)}.json`, text: JSON.stringify({ key: key(7), size: 0, createdAt: 1, lastUsed: 1, sourceName: "x", sourcePath: "x", profile: "p" }) },
      { op: "writeFile", area: "root", path: `entries/${key(7)}.pack/inner.txt`, text: "x" },
      { op: "lookup", key: key(7) },
    ],
  },
  {
    name: "failure markers with and without a source; alias round trip and unsafe keys",
    steps: [
      { op: "recordFailure", key: key(10), message: "no source" },
      { op: "recordFailure", key: key(11), message: "with source", source: { name: "m.pack", path: "$SRC/m.pack" } },
      { op: "lookupFailure", key: key(10) },
      { op: "lookupFailure", key: key(11) },
      { op: "writeAlias", exact: key(20), narrow: key(21) },
      { op: "resolveAlias", key: key(20) },
      { op: "writeAlias", exact: "short", narrow: key(21) },
      { op: "writeAlias", exact: key(22), narrow: "NOT HEX" },
      { op: "resolveAlias", key: key(22) },
      { op: "writeFile", area: "root", path: `aliases/${key(23)}.txt`, text: ` ${key(24)}\n` },
      { op: "resolveAlias", key: key(23) },
      { op: "writeFile", area: "root", path: `aliases/${key(25)}.txt`, text: "not a key" },
      { op: "resolveAlias", key: key(25) },
    ],
  },
  {
    name: "per-source cap: pinned entries survive; after unpin and evict the older one goes, with its alias",
    steps: [
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10 },
      { at: t(0, 1), op: "commit", key: key(2), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10 },
      { op: "listEntries" },
      { op: "writeAlias", exact: key(50), narrow: key(1) },
      { op: "writeAlias", exact: key(51), narrow: key(2) },
      { op: "evict" },
      { op: "listEntries" },
      { op: "unpinAll" },
      { op: "evict" },
      { op: "resolveAlias", key: key(50) },
      { op: "resolveAlias", key: key(51) },
      { op: "listEntries" },
    ],
  },
  {
    name: "budget evicts from the least recently used end and skips pinned entries",
    budgetBytes: 25,
    steps: [
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 10, unpinAfter: true },
      { at: t(0, 1000), op: "commit", key: key(2), sourceName: "b.pack", sourcePath: "$SRC/b.pack", profile: "p", bytes: 10, unpinAfter: true },
      { at: t(0, 2000), op: "commit", key: key(3), sourceName: "c.pack", sourcePath: "$SRC/c.pack", profile: "p", bytes: 10 },
      { op: "listEntries" },
      { op: "getInfo" },
      { at: t(0, 3000), op: "commit", key: key(4), sourceName: "d.pack", sourcePath: "$SRC/d.pack", profile: "p", bytes: 10 },
      { op: "listEntries" },
    ],
  },
  {
    name: "cleanTemp removes only files older than 15 minutes, directories included",
    steps: [
      { op: "writeFile", area: "root", path: "tmp/old.bin", text: "old" },
      { op: "writeFile", area: "root", path: "tmp/young.bin", text: "young" },
      { op: "writeFile", area: "root", path: "tmp/olddir/inner.bin", text: "inner" },
      { op: "setMtime", area: "root", path: "tmp/old.bin", mtimeMs: T0 - 15 * 60 * 1000 - 1 },
      { op: "setMtime", area: "root", path: "tmp/young.bin", mtimeMs: T0 - 15 * 60 * 1000 },
      { op: "setMtime", area: "root", path: "tmp/olddir", mtimeMs: T0 - 20 * 60 * 1000 },
      { op: "cleanTemp" },
      { op: "files" },
      { at: T0 + 1, op: "cleanTemp", olderThanMs: 0 },
      { op: "files" },
    ],
  },
  {
    name: "cleanTemp creates the temp directory",
    steps: [{ op: "cleanTemp" }, { op: "getInfo" }],
  },
  {
    name: "getInfo counts entries, size and a lone report; clear removes everything",
    steps: [
      { op: "getInfo" },
      { op: "writeFile", area: "root", path: "reports/x.pack.report.txt", text: "r" },
      { op: "getInfo" },
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 123 },
      { op: "commit", key: key(2), sourceName: "b.pack", sourcePath: "$SRC/b.pack", profile: "p", bytes: 77 },
      { op: "getInfo" },
      { op: "writeFile", area: "root", path: "host-cache/scan.bin", text: "scan" },
      { op: "writeFile", area: "root", path: "logs/a.pack.host.log", text: "log" },
      { op: "clear" },
      { op: "getInfo" },
    ],
  },
  {
    name: "listEntries skips unreadable, unsafe and non-entry json files",
    steps: [
      { op: "commit", key: key(1), sourceName: "a.pack", sourcePath: "$SRC/a.pack", profile: "p", bytes: 5 },
      { op: "writeFile", area: "root", path: "entries/broken.json", text: "{not json" },
      { op: "writeFile", area: "root", path: `entries/${key(9)}.failed.json`, text: JSON.stringify({ key: key(9), message: "m", createdAt: 1 }) },
      { op: "writeFile", area: "root", path: "entries/unsafe.json", text: JSON.stringify({ key: "UNSAFE", size: 1 }) },
      { op: "writeFile", area: "root", path: "entries/readme.txt", text: "x" },
      { op: "listEntries" },
      { op: "getInfo" },
    ],
  },
  {
    name: "removeLegacyUserDataCache removes the old folder once",
    steps: [
      { op: "removeLegacy" },
      { op: "writeFile", area: "src", path: "userdata/workshop-optimizer/entries/x.pack", text: "x" },
      { op: "removeLegacy" },
      { op: "removeLegacy" },
    ],
  },
  {
    name: "ensureDirectories layout is created by the first write",
    steps: [{ op: "recordFailure", key: key(1), message: "m" }],
  },
];
