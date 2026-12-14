import { readdir } from "node:fs/promises";
import * as nodePath from "node:path";

import { planPackImport, type ExistingPackFilePaths } from "../../../src/utility/packImportPlan";
import {
  makeTempRoot,
  normalizeRoot,
  normalizeRootPaths,
  removeTempRoot,
  writeTree,
  type ContentSpec,
  type TreeFile,
} from "./common";

interface ImportSource {
  /** Root-relative with forward slashes, or an absolute-looking raw string when raw is true. */
  path: string;
  kind: "file" | "folder";
  raw?: boolean;
}
interface ImportCase {
  id: string;
  note?: string;
  files: Array<{ path: string; content: ContentSpec }>;
  dirs?: string[];
  sources: ImportSource[];
  targetFolder: string;
  existing?: ExistingPackFilePaths;
  changes?: Array<{ field: string; decision: string }>;
}

const tsv = (second: string, extra = "") => `key\ttext\n${second}\n${extra}`;
const f = (path: string, content: ContentSpec = "x") => ({ path, content });

const CASES: ImportCase[] = [
  {
    id: "folder-and-loose-file-with-tsv-metadata-override",
    files: [
      f("pack/db/example_tables/data__.tsv", "key\n#example_tables;3;db/example_tables/data__\n"),
      f("loose/loose.png", "png"),
    ],
    sources: [
      { path: "pack", kind: "folder" },
      { path: "loose/loose.png", kind: "file" },
    ],
    targetFolder: "ui\\skins",
  },
  ...[
    ["empty", ""],
    ["single-segment", "ui"],
    ["backslashes", "ui\\skins"],
    ["forward-slashes-trailing", "ui/skins/"],
    ["leading-backslash", "\\ui\\"],
    ["leading-forward-slash", "/ui"],
    ["dot-prefix", ".\\ui"],
    ["doubled-separators", "ui//skins\\\\deep"],
    ["surrounding-spaces", "  ui  "],
    ["parent-segment", "../ui"],
    ["parent-segment-middle", "ui\\..\\x"],
    ["parent-only", ".."],
    ["dots-in-name-are-not-parent", "ui\\..hidden"],
    ["unicode", "ui\\Ünï"],
  ].map(([name, target]): ImportCase => ({
    id: `target-folder-${name}`,
    files: [f("a/first.png"), f("a/sub/second.png")],
    sources: [
      { path: "a", kind: "folder" },
      { path: "a/first.png", kind: "file" },
    ],
    targetFolder: target,
  })),
  {
    id: "folder-walk-order-sorts-files-and-folders-together-by-name",
    note: "Entries are sorted with localeCompare by name only (files and folders interleave); recursion is depth-first in that order.",
    files: [
      f("t/b.txt"),
      f("t/A.txt"),
      f("t/a2.txt"),
      f("t/B2/inner.txt"),
      f("t/10.txt"),
      f("t/9.txt"),
      f("t/_under.txt"),
      f("t/-dash.txt"),
      f("t/c/z.txt"),
      f("t/c/Y.txt"),
      f("t/c.txt"),
    ],
    sources: [{ path: "t", kind: "folder" }],
    targetFolder: "",
  },
  {
    id: "folder-walk-order-non-ascii",
    files: [f("n/é.txt"), f("n/e.txt"), f("n/f.txt"), f("n/Z.txt"), f("n/ä.txt")],
    sources: [{ path: "n", kind: "folder" }],
    targetFolder: "",
    changes: [{ field: "expect.items order", decision: "D-COLLATION" }],
  },
  {
    id: "source-order-is-preserved-across-sources",
    files: [f("one/b.png"), f("two/a.png"), f("three.png")],
    sources: [
      { path: "two", kind: "folder" },
      { path: "three.png", kind: "file" },
      { path: "one", kind: "folder" },
    ],
    targetFolder: "x",
  },
  {
    id: "existing-pack-and-unsaved-conflicts",
    note: "Conflict keys are normalized (slashes, case, trim); unsaved wins over pack when both match.",
    files: [f("c/first.png"), f("c/Second.png"), f("c/third.png"), f("c/fourth.png"), f("c/fifth.png")],
    sources: [{ path: "c", kind: "folder" }],
    targetFolder: "UI",
    existing: {
      pack: ["ui\\first.png", "UI/SECOND.PNG", "ui\\third.png", " /ui//Fifth.png "],
      unsaved: ["Ui\\THIRD.png", "ui\\fourth.png"],
    },
  },
  {
    id: "existing-lists-with-unicode-case",
    files: [f("c/Éa.png"), f("c/ÉB.png")],
    sources: [{ path: "c", kind: "folder" }],
    targetFolder: "",
    existing: { pack: ["éa.png"], unsaved: ["éb.png"] },
  },
  {
    id: "duplicate-destinations-case-insensitive",
    files: [f("d1/foo.png"), f("d2/FOO.png"), f("d3/Foo.PNG")],
    sources: [
      { path: "d1", kind: "folder" },
      { path: "d2", kind: "folder" },
      { path: "d3", kind: "folder" },
    ],
    targetFolder: "",
  },
  {
    id: "duplicate-destinations-unicode-case",
    files: [f("d1/É.png"), f("d2/é.png")],
    sources: [
      { path: "d1", kind: "folder" },
      { path: "d2", kind: "folder" },
    ],
    targetFolder: "",
  },
  {
    id: "same-file-picked-twice",
    files: [f("s/a.png")],
    sources: [
      { path: "s/a.png", kind: "file" },
      { path: "s/a.png", kind: "file" },
    ],
    targetFolder: "ui",
  },
  {
    id: "files-from-different-folders-same-name-conflict",
    files: [f("p/x.png"), f("q/x.png")],
    sources: [
      { path: "p/x.png", kind: "file" },
      { path: "q/x.png", kind: "file" },
    ],
    targetFolder: "",
  },
  {
    id: "traversal-and-duplicate-errors-keep-input-order",
    files: [f("u/first.png"), f("u/second.png")],
    sources: [
      { path: "u/first.png", kind: "file" },
      { path: "u/second.png", kind: "file" },
    ],
    targetFolder: "../ui",
  },
  {
    id: "empty-name-source-is-rejected",
    sources: [
      { path: "", kind: "file", raw: true },
      { path: "/", kind: "file", raw: true },
    ],
    files: [],
    targetFolder: "",
  },
  {
    id: "raw-file-sources-use-basename-of-either-separator",
    note: "Sources need not exist when they are not .tsv: the basename is taken after normalizing both separators.",
    files: [],
    sources: [
      { path: "C:\\Users\\someone\\My Mods\\pic.png", kind: "file", raw: true },
      { path: "/home/someone/other/Pic2.png", kind: "file", raw: true },
      { path: "relative/dir/pic3.png", kind: "file", raw: true },
      { path: "justname.png", kind: "file", raw: true },
      { path: "trailing/sep/", kind: "file", raw: true },
    ],
    targetFolder: "ui",
  },
  {
    id: "folder-source-missing-reports-readdir-error",
    note: "The message is Node's readdir error text (scandir); the Rust port must reproduce or map it.",
    files: [f("ok/a.png")],
    sources: [
      { path: "missing-folder", kind: "folder" },
      { path: "ok", kind: "folder" },
    ],
    targetFolder: "",
    changes: [{ field: "expect.errors[].message", decision: "D-LOG-TEXT" }],
  },
  {
    id: "folder-source-that-is-a-file-reports-error",
    files: [f("plain.txt")],
    sources: [{ path: "plain.txt", kind: "folder" }],
    targetFolder: "",
    changes: [{ field: "expect.errors[].message", decision: "D-LOG-TEXT" }],
  },
  {
    id: "empty-folder-and-nested-empty-folders",
    files: [f("keep/a.png")],
    dirs: ["empty", "keep/also-empty", "keep/deep/er/est"],
    sources: [
      { path: "empty", kind: "folder" },
      { path: "keep", kind: "folder" },
    ],
    targetFolder: "",
  },
  {
    id: "file-source-that-is-really-a-folder-is-listed-as-a-file",
    files: [f("dir/inner.png")],
    sources: [{ path: "dir", kind: "file" }],
    targetFolder: "ui",
  },
  {
    id: "tsv-metadata-variants",
    files: [
      f("m/override.tsv", tsv("#example_tables;3;db/example_tables/data__")),
      f("m/fallback-empty-name.tsv", tsv("#example_tables;3;")),
      f("m/fallback-whitespace-name.tsv", tsv("#example_tables;3;   ")),
      f("m/forward-and-dot.tsv", tsv("#example_tables;3;./db/example_tables/x__")),
      f("m/upper-ext-in-name.tsv", tsv("#example_tables;3;db/example_tables/x__.TSV")),
      f("m/leading-space.tsv", tsv("   # example_tables ; 3 ; db/example_tables/spaced__  ")),
      f("m/two-parts.tsv", tsv("#example_tables;3")),
      f("m/bare-hash.tsv", tsv("#")),
      f("m/empty-table.tsv", tsv("#;3;db/x/y__")),
      f("m/bad-version-text.tsv", tsv("#t;abc;db/t/x__")),
      f("m/negative-version.tsv", tsv("#t;-1;db/t/x__")),
      f("m/fractional-version.tsv", tsv("#t;1.5;db/t/x__")),
      f("m/empty-version.tsv", tsv("#t;;db/t/x__")),
      f("m/zero-version.tsv", tsv("#t;0;db/t/zero__")),
      f("m/extra-parts.tsv", tsv("#t;1;db/t/extra__;more;parts")),
      f("m/traversal-in-metadata.tsv", tsv("#t;1;../../escape")),
      f("m/traversal-backslashes.tsv", tsv("#t;1;db\\..\\..\\escape")),
      f("m/dotdot-name.tsv", tsv("#t;1;db/t/..hidden")),
      f("m/loc.tsv", tsv("#Loc;1;text/db/example.loc")),
      f("m/not-metadata.tsv", tsv("just,data")),
      f("m/only-header.tsv", "key\ttext"),
      f("m/empty.tsv", ""),
      f("m/lone-newline.tsv", "\n"),
      f("m/two-newlines.tsv", "\n\n#t;1;db/t/third__\n"),
      f("m/crlf.tsv", "key\r\n#t;1;db/t/crlf__\r\nrow\r\n"),
      f("m/lone-cr.tsv", "key\r#t;1;db/t/cr__\rrow\r"),
      f("m/UPPER.TSV", tsv("#t;1;db/t/upper__")),
      f("m/mixed.TsV", tsv("#t;1;db/t/mixed__")),
      f("m/not-tsv.txt", tsv("#t;1;db/t/ignored__")),
      f("m/tsv-in-name.tsv.bak", tsv("#t;1;db/t/ignored__")),
      f("m/bom.tsv", `\uFEFFkey\n#t;1;db/t/bom__\n`),
      f("m/second-line-bom.tsv", `key\n\uFEFF#t;1;db/t/bom2__\n`),
      f("m/long-first-line.tsv", { concat: [{ repeat: "k", count: 20000 }, "\n#t;1;db/t/long__\n"] }),
      f("m/first-line-4095.tsv", { concat: [{ repeat: "k", count: 4095 }, "\n#t;1;db/t/edge4095__\n"] }),
      f("m/first-line-4096.tsv", { concat: [{ repeat: "k", count: 4096 }, "\n#t;1;db/t/edge4096__\n"] }),
      f("m/second-line-splits-reads.tsv", {
        concat: [{ repeat: "k", count: 4090 }, "\n#t;1;db/t/", { repeat: "n", count: 30 }, "__\n"],
      }),
      f("m/multibyte-split.tsv", { concat: [{ repeat: "é", count: 2047 }, "k\n#t;1;db/t/multibyte__\n"] }),
      f("m/invalid-utf8-head.tsv", {
        concat: [{ base64: Buffer.from([0xff, 0xfe, 0x6b, 0x0a]).toString("base64") }, "#t;1;db/t/badutf__\n"],
      }),
      f("m/no-newline-metadata-last.tsv", "key\n#t;1;db/t/nonl__"),
      f("m/metadata-after-blank.tsv", "key\n\n#t;1;db/t/late__\n"),
    ],
    sources: [{ path: "m", kind: "folder" }],
    targetFolder: "ui",
  },
  {
    id: "tsv-metadata-override-collides-with-existing-and-each-other",
    files: [
      f("n/a.tsv", tsv("#t;1;db/t/same__")),
      f("n/b.tsv", tsv("#t;1;DB/T/SAME__")),
      f("n/c.tsv", tsv("#t;1;db/t/taken__")),
      f("n/d.tsv", tsv("#t;1;db/t/unsaved__")),
    ],
    sources: [{ path: "n", kind: "folder" }],
    targetFolder: "ignored-by-override",
    existing: { pack: ["db\\t\\taken__"], unsaved: ["db\\t\\unsaved__"] },
  },
  {
    id: "tsv-unreadable-head-keeps-normal-file",
    note: "A .tsv file source that does not exist (or is a directory) cannot be read, so it stays a normal disk file.",
    files: [f("dirtsv.tsv/inner.txt")],
    sources: [
      { path: "missing.tsv", kind: "file" },
      { path: "dirtsv.tsv", kind: "file" },
    ],
    targetFolder: "ui",
  },
  {
    id: "tsv-source-file-at-top-level-uses-basename-for-fallback",
    files: [f("top/data__.tsv", tsv("#example_tables;3;"))],
    sources: [{ path: "top/data__.tsv", kind: "file" }],
    targetFolder: "db\\example_tables",
  },
  {
    id: "no-sources",
    files: [],
    sources: [],
    targetFolder: "ui",
  },
];

export const buildPackImportPlanFixture = async () => {
  const cases = [];
  for (const spec of CASES) {
    const root = makeTempRoot("whmm-s24-import");
    try {
      const treeFiles: TreeFile[] = spec.files.map((file) => ({ path: file.path, content: file.content }));
      writeTree(root, { files: treeFiles, dirs: spec.dirs });
      const sources = spec.sources.map((source) => ({
        path: source.raw ? source.path : nodePath.join(root, ...source.path.split("/")),
        kind: source.kind,
      }));
      const plan = await planPackImport({
        sources,
        targetFolder: spec.targetFolder,
        existingPackFilePaths: spec.existing ?? { pack: [], unsaved: [] },
        readDir: async (directoryPath) =>
          (await readdir(directoryPath, { withFileTypes: true })).map((entry) => ({
            name: entry.name,
            kind: entry.isDirectory() ? ("folder" as const) : ("file" as const),
          })),
      });
      cases.push({
        ...spec,
        existing: spec.existing ?? { pack: [], unsaved: [] },
        expect: {
          items: plan.items.map((item) => ({
            diskPath: normalizeRoot(item.diskPath, root),
            packFilePath: item.packFilePath,
            isRpfmTsv: item.isRpfmTsv,
            conflictsWith: item.conflictsWith ?? null,
          })),
          errors: plan.errors.map((error) => ({
            diskPath: normalizeRoot(error.diskPath, root),
            // Pack paths in messages keep their backslashes; only OS paths (readdir errors) are normalized.
            message: normalizeRootPaths(error.message, root),
          })),
        },
      });
    } finally {
      removeTempRoot(root);
    }
  }
  return {
    schema: "s24-pack-import-plan/1",
    notes: [
      "files/dirs describe a synthetic tree under $ROOT; sources are root-relative unless raw. diskPath (and readdir error messages) are normalized: $ROOT for the temp root, forward slashes; pack paths in messages are verbatim.",
      "readDir: dir entries are 'folder', everything else (files, symlinks) 'file'. readFileHead is the default (4096-byte reads until two newlines).",
      "Fixture expectations: items in plan order, then errors in discovery order. conflictsWith null means absent.",
    ],
    cases,
  };
};
