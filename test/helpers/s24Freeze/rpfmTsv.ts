import { serializePackFileDataToBuffer } from "../../../src/packFileSerializer";
import type { DBVersion, SCHEMA_FIELD_TYPE, SchemaField } from "../../../src/packFileTypes";
import { getRpfmTsvMetadata, convertRpfmTsvToPackedFile } from "../../../src/utility/rpfmTsv";
import { materialize, type ContentSpec } from "./common";

/** Minimal schema column; the rest of DBField is filled with the defaults the fixture documents. */
export interface SchemaColumn {
  name: string;
  type: SCHEMA_FIELD_TYPE;
  key?: boolean;
  default?: string;
}
export interface SchemaSpec {
  version: number;
  columns: SchemaColumn[];
}

export const toDbVersion = (spec: SchemaSpec): DBVersion => ({
  version: spec.version,
  fields: spec.columns.map((column) => ({
    name: column.name,
    field_type: column.type,
    default_value: column.default ?? "",
    is_key: column.key ?? false,
    is_filename: false,
    is_reference: [],
    description: "",
    ca_order: 0,
    is_bitwise: 0,
    enum_values: {},
  })),
});

export type SchemaSet = Record<string, SchemaSpec[]>;

const ALL_TYPES: SchemaSpec = {
  version: 3,
  columns: [
    { name: "key", type: "StringU8", key: true },
    { name: "amount", type: "I32", default: "7" },
    { name: "enabled", type: "Boolean", default: "true" },
    { name: "ratio", type: "F32", default: "0.5" },
    { name: "opt", type: "OptionalStringU8", default: "dflt" },
    { name: "big", type: "I64", default: "9" },
    { name: "small", type: "I16", default: "-2" },
    { name: "colour", type: "ColourRGB", default: "255" },
    { name: "precise", type: "F64", default: "1.25" },
    { name: "title", type: "StringU16", default: "title-default" },
  ],
};

export const SCHEMA_SETS: Record<string, SchemaSet> = {
  main: {
    example_tables: [
      ALL_TYPES,
      {
        version: 2,
        columns: [
          { name: "key", type: "StringU8", key: true },
          { name: "amount", type: "I32" },
        ],
      },
    ],
    other_tables: [{ version: 1, columns: [{ name: "id", type: "StringU8", key: true }] }],
  },
  empty: {},
  proto: { example_tables: [ALL_TYPES] },
};

const HEADER_ALL = "key\tamount\tenabled\tratio\topt\tbig\tsmall\tcolour\tprecise\ttitle";
const META_ALL = "#example_tables;3;db/example_tables/data__";

const rows = (...rowLines: string[]) => rowLines.join("\n");
const tsv = (header: string, meta: string, ...rowLines: string[]) => [header, meta, ...rowLines].join("\n");
const ALL = (meta = META_ALL, ...rowLines: string[]) => tsv(HEADER_ALL, meta, ...rowLines);

interface ConvertCase {
  id: string;
  note?: string;
  contents: ContentSpec;
  fallback?: string;
  source?: string;
  schemas?: keyof typeof SCHEMA_SETS;
  changes?: Array<{ field: string; decision: string }>;
}

const SRC = "C:/mods/modding/my_mod/db/example_tables/data__.tsv";

const CONVERT_CASES: ConvertCase[] = [
  {
    id: "all-field-types-two-rows",
    contents: ALL(
      META_ALL,
      "alpha\t12\ttrue\t1.5\topt text\t123456789\t-7\t65280\t3.14159265358979\tTitle é",
      "beta\t-1\tfalse\t0\t\t0\t32767\t0\t-2.5\t",
    ),
  },
  {
    id: "values-fall-back-to-schema-defaults-when-invalid",
    note: "buildCellFromString: an invalid or empty value for a typed column silently becomes the field default.",
    contents: ALL(META_ALL, "row\tabc\tmaybe\tnotanumber\t\t1.5\t1e3\t\t\t", "row2\t+5\t\t\t0\t\t1e3\t-\tInfinity\t"),
  },
  {
    id: "integer-forms",
    contents: ALL(
      META_ALL,
      "a\t 12 \tYES\t1\t\t-0\t0\t0\t0\t",
      "b\t007\tNo\t1\t\t+3\t- 3\t00\t0\t",
      "c\t2147483647\t1\t1\t\t-9223372036854775808\t32767\t16777215\t0\t",
    ),
  },
  {
    id: "int64-beyond-double-precision",
    note: "Cells go through Number(), so 9223372036854775807 becomes the double 9223372036854775808 before encoding.",
    contents: ALL(
      META_ALL,
      "a\t0\ttrue\t0\t\t4611686018427387904\t0\t0\t0\t",
      "b\t0\ttrue\t0\t\t-9223372036854775808\t0\t0\t0\t",
      "c\t0\ttrue\t0\t\t9007199254740993\t0\t0\t0\t",
    ),
  },
  {
    id: "int64-max-literal-rounds-up-and-fails-to-serialize",
    changes: [{ field: "expect.serializeError", decision: "TS-ODDITY-NODE-RANGE-ERROR-TEXT" }],
    note: "The converter accepts it (a double 2^63) but serializePackFileDataToBuffer throws a RangeError: serializeError is frozen, the converter output rows are not an error.",
    contents: ALL(META_ALL, "a\t0\ttrue\t0\t\t9223372036854775807\t0\t0\t0\t"),
  },
  {
    id: "i32-overflow-fails-to-serialize",
    changes: [{ field: "expect.serializeError", decision: "TS-ODDITY-NODE-RANGE-ERROR-TEXT" }],
    contents: ALL(META_ALL, "a\t2147483648\ttrue\t0\t\t0\t0\t0\t0\t"),
  },
  {
    id: "i16-overflow-fails-to-serialize",
    changes: [{ field: "expect.serializeError", decision: "TS-ODDITY-NODE-RANGE-ERROR-TEXT" }],
    contents: ALL(META_ALL, "a\t0\ttrue\t0\t\t0\t40000\t0\t0\t"),
  },
  {
    id: "i16-huge-integer-literal-fails-to-serialize",
    changes: [{ field: "expect.serializeError", decision: "TS-ODDITY-NODE-RANGE-ERROR-TEXT" }],
    contents: ALL(META_ALL, "a\t0\ttrue\t0\t\t0\t99999999999999999999\t0\t0\t"),
  },
  {
    id: "colour-rgb-above-24-bits-and-negative",
    note: "ColourRGB is written as an I32; there is no 0xFFFFFF clamp.",
    contents: ALL(META_ALL, "a\t0\ttrue\t0\t\t0\t0\t16777216\t0\t", "b\t0\ttrue\t0\t\t0\t0\t-1\t0\t"),
  },
  {
    id: "float-forms",
    contents: ALL(
      META_ALL,
      "a\t0\ttrue\t1e3\t\t0\t0\t0\t0x10\t",
      "b\t0\ttrue\t 2.5 \t\t0\t0\t0\t-0\t",
      "c\t0\ttrue\t1,5\t\t0\t0\t0\t.5\t",
      "d\t0\ttrue\t3.4e39\t\t0\t0\t0\t1e400\t",
    ),
  },
  {
    id: "boolean-forms",
    contents: ALL(
      META_ALL,
      ...["TRUE", "true", " yes ", "1", "False", "no", "0", "", "2", "y", "t"].map(
        (value, index) => `r${index}\t0\t${value}\t0\t\t0\t0\t0\t0\t`,
      ),
    ),
  },
  {
    id: "optional-and-plain-strings",
    note: "OptionalStringU8: empty means absent (presence byte 0); '0' is a real string; StringU8 keeps empty strings.",
    contents: ALL(
      META_ALL,
      "\t0\ttrue\t0\t\t0\t0\t0\t0\t",
      "k\t0\ttrue\t0\t0\t0\t0\t0\t0\t0",
      "k2\t0\ttrue\t0\t  padded  \t0\t0\t0\t0\t  t  ",
      "emoji\t0\ttrue\t0\t😀é\t0\t0\t0\t0\t😀é",
    ),
  },
  {
    id: "short-rows-pad-with-empty-values",
    contents: ALL(META_ALL, "only-key", "key\t3", "x\t1\ttrue"),
  },
  {
    id: "blank-lines-skipped-but-whitespace-lines-are-rows",
    contents: `${HEADER_ALL}\n${META_ALL}\n\nfirst\t1\n   \n\nlast\t2\n\n`,
  },
  {
    id: "crlf-line-endings",
    contents: `${HEADER_ALL}\r\n${META_ALL}\r\nrow\t4\r\n`,
  },
  {
    id: "bom-and-header-whitespace",
    contents: `\uFEFF key \t amount\tenabled\tratio\topt\tbig\tsmall\tcolour\tprecise\ttitle \n${META_ALL}\nrow\t1\n`,
  },
  {
    id: "columns-in-any-order",
    contents: tsv(
      "title\tkey\tprecise\tamount\tenabled\tratio\topt\tbig\tsmall\tcolour",
      META_ALL,
      "T\tK\t2.5\t3\ttrue\t1\tO\t4\t5\t6",
    ),
  },
  {
    id: "no-data-rows",
    contents: ALL(META_ALL),
  },
  {
    id: "metadata-with-rpfm-trailing-tabs",
    contents: ALL(`${META_ALL}\t\t\t\t\t\t\t\t\t`, "row\t1"),
  },
  {
    id: "metadata-variants-normalise-the-packed-name",
    contents: ALL("#example_tables;3;./db\\example_tables/Sub/Data__.TSV ", "row\t1"),
  },
  {
    id: "metadata-empty-name-uses-fallback",
    contents: ALL("#example_tables;3;", "row\t1"),
    fallback: "db\\example_tables\\fallback__.tsv",
  },
  {
    id: "metadata-blank-name-uses-fallback-with-slashes",
    contents: ALL("#example_tables;3;   ", "row\t1"),
    fallback: "db/example_tables/fallback2__",
  },
  {
    id: "metadata-whitespace-around-parts",
    contents: ALL("  #  example_tables  ;  3  ;  db/example_tables/spaced__  ", "row\t1"),
  },
  {
    id: "metadata-extra-parts-ignored",
    contents: ALL("#example_tables;3;db/example_tables/extra__;ignored;more", "row\t1"),
  },
  {
    id: "metadata-unusedtables-root",
    contents: ALL("#example_tables;3;unusedtables/example_tables/spare__", "row\t1"),
  },
  {
    id: "metadata-older-version-uses-its-schema",
    contents: tsv("key\tamount", "#example_tables;2;db/example_tables/old__", "x\t5"),
  },
  {
    id: "metadata-version-forms",
    note: "Version goes through Number(): '3.0' and ' 03 ' are integers; the empty string is 0 (no schema here).",
    contents: ALL("#example_tables; 03 ;db/example_tables/v__", "row\t1"),
  },
  {
    id: "loc-table",
    contents: tsv(
      "key\ttext\ttooltip",
      "#Loc;1;text/db/example.loc",
      "k1\thello\ttrue",
      "k2\tline with é\tfalse",
      "k3\t\t",
    ),
  },
  {
    id: "loc-table-name-is-case-insensitive-and-extension-normalised",
    contents: tsv("key\ttext\ttooltip", "#LOC;1;text\\db\\Example.LOC", "k1\thello\t1"),
  },
  {
    id: "loc-version-in-metadata-is-ignored-for-schema-but-kept-as-version",
    contents: tsv("key\ttext\ttooltip", "#Loc;7;text/db/example.loc", "k1\thello\t1"),
  },
  {
    id: "loc-fallback-name",
    contents: tsv("key\ttext\ttooltip", "#Loc;1;", "k1\thello\t1"),
    fallback: "text\\db\\fallback.loc",
  },
  { id: "no-second-line-returns-undefined", contents: "key\tamount" },
  { id: "empty-file-returns-undefined", contents: "" },
  { id: "second-line-without-hash-returns-undefined", contents: "key\tamount\nrow\t1" },
  { id: "metadata-with-two-parts-returns-undefined", contents: "key\tamount\n#example_tables;3\nrow\t1" },
  { id: "metadata-hash-only-returns-undefined", contents: "key\tamount\n#\nrow\t1" },
  { id: "second-line-indented-hash-is-metadata", contents: ALL(`\t ${META_ALL}`, "row\t1") },

  // ---- errors ------------------------------------------------------------------------------------------------------
  { id: "error-empty-table-name", contents: "key\n#;3;db/example_tables/x__\n" },
  { id: "error-version-not-a-number", contents: "key\n#example_tables;abc;db/example_tables/x__\n" },
  { id: "error-version-negative", contents: "key\n#example_tables;-1;db/example_tables/x__\n" },
  { id: "error-version-fractional", contents: "key\n#example_tables;1.5;db/example_tables/x__\n" },
  { id: "error-version-infinity", contents: "key\n#example_tables;Infinity;db/example_tables/x__\n" },
  { id: "error-name-and-fallback-both-empty", contents: "key\n#example_tables;3;\n", fallback: "" },
  { id: "error-name-is-only-dot-slash", contents: "key\n#example_tables;3;./\n" },
  { id: "error-name-is-only-tsv", contents: "key\n#example_tables;3;.tsv\n" },
  { id: "error-not-a-db-path", contents: ALL("#example_tables;3;ui/example_tables/x__", "row\t1") },
  { id: "error-db-path-without-file", contents: ALL("#example_tables;3;db/example_tables", "row\t1") },
  { id: "error-db-path-empty-table-folder", contents: ALL("#example_tables;3;db//x__", "row\t1") },
  { id: "error-table-name-does-not-match-path", contents: ALL("#example_tables;3;db/other_tables/x__", "row\t1") },
  {
    id: "error-table-name-case-sensitive-against-path",
    contents: ALL("#Example_Tables;3;db/example_tables/x__", "row\t1"),
  },
  {
    id: "error-loc-path-parsed-as-db-path-mismatch",
    contents: tsv("key\ttext\ttooltip", "#example_tables;1;text/db/x.loc", "k\tt\t1"),
  },
  {
    id: "error-loc-without-loc-extension",
    contents: tsv("key\ttext\ttooltip", "#Loc;1;db/example_tables/x__", "k\tt\t1"),
  },
  {
    id: "error-no-schema-for-table",
    contents: tsv("id", "#missing_tables;1;db/missing_tables/x__", "a"),
    schemas: "main",
  },
  {
    id: "error-no-schema-for-version",
    contents: tsv("key\tamount", "#example_tables;9;db/example_tables/x__", "a\t1"),
  },
  { id: "error-no-schema-at-all", contents: ALL(META_ALL, "row\t1"), schemas: "empty" },
  {
    id: "error-table-named-like-an-object-prototype-member",
    note: "tableSchemas[name] reads inherited members: a table called 'constructor' hits Object.prototype.constructor and throws a TypeError instead of 'No schema'.",
    contents: tsv("key", "#constructor;1;db/constructor/x__", "a"),
    changes: [{ field: "expect.error", decision: "TS-ODDITY-PROTOTYPE-KEY" }],
  },
  {
    id: "error-table-named-proto",
    contents: tsv("key", "#__proto__;1;db/__proto__/x__", "a"),
    changes: [{ field: "expect.error", decision: "TS-ODDITY-PROTOTYPE-KEY" }],
  },
  { id: "error-unknown-column", contents: tsv(`${HEADER_ALL}\textra`, META_ALL, "row\t1") },
  { id: "error-duplicate-column", contents: tsv(`${HEADER_ALL}\tamount`, META_ALL, "row\t1") },
  { id: "error-empty-header-cell", contents: tsv(`${HEADER_ALL}\t`, META_ALL, "row\t1") },
  { id: "error-empty-header-line", contents: tsv("", META_ALL, "row\t1") },
  { id: "error-header-case-mismatch", contents: tsv(HEADER_ALL.replace("amount", "Amount"), META_ALL, "row\t1") },
  { id: "error-unknown-and-missing-columns-report-mismatch-first", contents: tsv("key\tbogus", META_ALL, "row\t1") },
  { id: "error-missing-columns", contents: tsv("key\tamount\tenabled", META_ALL, "row\t1\ttrue") },
  { id: "error-missing-columns-single", contents: tsv(HEADER_ALL.replace("\ttitle", ""), META_ALL, "row\t1") },
  { id: "error-row-too-many-columns", contents: ALL(META_ALL, `${"x\t".repeat(10)}y`) },
  { id: "error-row-too-many-columns-trailing-tab", contents: ALL(META_ALL, `a\t1${"\t".repeat(9)}`) },
  { id: "ok-row-with-exact-columns-and-trailing-empties", contents: ALL(META_ALL, `a\t1${"\t".repeat(8)}`) },
  { id: "error-first-bad-row-wins", contents: ALL(META_ALL, "ok\t1", `${"x\t".repeat(12)}`, `${"y\t".repeat(15)}`) },
  {
    id: "error-source-path-in-messages",
    contents: ALL("#example_tables;3;ui/x", "row"),
    source: "D:/some folder/ü/data.tsv",
  },
];

const FALLBACK_DEFAULT = "db\\example_tables\\data__.tsv";

const cellsOf = (fields: SchemaField[]) =>
  fields.map((cell) => {
    const amended = cell as SchemaField & { name?: string; resolvedKeyValue?: string };
    return {
      name: amended.name ?? null,
      type: cell.type,
      isKey: cell.isKey ?? null,
      resolvedKeyValue: amended.resolvedKeyValue ?? null,
      fields: cell.fields.map((field) => ({ type: field.type, val: field.val as unknown })),
    };
  });

/** Numbers JSON cannot carry are written as strings. */
const jsonSafe = <T>(value: T): T =>
  JSON.parse(
    JSON.stringify(value, (_key, item) => {
      if (typeof item === "number" && !Number.isFinite(item)) return String(item);
      if (Object.is(item, -0)) return "-0";
      return item;
    }),
  );

export const runConvert = (c: ConvertCase) => {
  const schemas = Object.fromEntries(
    Object.entries(SCHEMA_SETS[c.schemas ?? "main"]).map(([table, versions]) => [table, versions.map(toDbVersion)]),
  ) as Record<string, DBVersion[]>;
  const contents = materialize(c.contents).toString("utf8");
  try {
    const file = convertRpfmTsvToPackedFile(contents, c.fallback ?? FALLBACK_DEFAULT, schemas, c.source ?? SRC);
    if (!file) return { kind: "undefined" as const };
    const schemaFields = file.schemaFields ?? [];
    const width = file.tableSchema!.fields.length;
    const rowsOut = [];
    for (let i = 0; i < schemaFields.length; i += width) rowsOut.push(cellsOf(schemaFields.slice(i, i + width)));
    let tableBytesBase64: string | null = null;
    let serializeError: string | null = null;
    try {
      tableBytesBase64 = serializePackFileDataToBuffer(file).toString("base64");
    } catch (error) {
      serializeError = error instanceof Error ? error.message : String(error);
    }
    return jsonSafe({
      kind: "file" as const,
      name: file.name,
      version: file.version ?? null,
      schemaVersion: file.tableSchema!.version,
      schemaColumns: file.tableSchema!.fields.map((field) => field.name),
      rows: rowsOut,
      tableBytesBase64,
      serializeError,
    });
  } catch (error) {
    return { kind: "error" as const, message: error instanceof Error ? error.message : String(error) };
  }
};

const METADATA_CASES: Array<{ line: string; fallback: string }> = [
  { line: "#example_tables;3;db/example_tables/data__", fallback: "fb" },
  { line: "#example_tables;3;db/example_tables/data__\t\t\t", fallback: "fb" },
  { line: "   #example_tables;3;x   ", fallback: "fb" },
  { line: "#example_tables;3;", fallback: "dir\\sub/file.tsv" },
  { line: "#example_tables;3;", fallback: "./dir/file.TSV" },
  { line: "#example_tables;3;./a/b.tsv", fallback: "fb" },
  { line: "#example_tables;3;a//b\\\\c", fallback: "fb" },
  { line: "#example_tables;03;x", fallback: "fb" },
  { line: "#example_tables;0;x", fallback: "fb" },
  { line: "#example_tables;;x", fallback: "fb" },
  { line: "#example_tables; ;x", fallback: "fb" },
  { line: "#example_tables;3", fallback: "fb" },
  { line: "#example_tables", fallback: "fb" },
  { line: "#", fallback: "fb" },
  { line: "", fallback: "fb" },
  { line: "no hash;3;x", fallback: "fb" },
  { line: "#;3;x", fallback: "fb" },
  { line: "# ;3;x", fallback: "fb" },
  { line: "#t;abc;x", fallback: "fb" },
  { line: "#t;-1;x", fallback: "fb" },
  { line: "#t;1.5;x", fallback: "fb" },
  { line: "#t;1e2;x", fallback: "fb" },
  { line: "#t;0x10;x", fallback: "fb" },
  { line: "#t;Infinity;x", fallback: "fb" },
  { line: "#t;1;", fallback: "" },
  { line: "#t;1;./", fallback: "fb" },
  { line: "#t;1;.tsv", fallback: "fb" },
  { line: "#t;1;A.TSV", fallback: "fb" },
  { line: "#t;1;a.tsv.tsv", fallback: "fb" },
  { line: "#t;1;a.tsvx", fallback: "fb" },
  { line: "#t;1;..\\a", fallback: "fb" },
  { line: "#t;1;é/Ü", fallback: "fb" },
  { line: "#t;1;x;y;z", fallback: "fb" },
];

export const buildRpfmTsvFixture = () => {
  const schemaSets = SCHEMA_SETS;
  const metadata = METADATA_CASES.map(({ line, fallback }) => {
    try {
      const result = getRpfmTsvMetadata(line, fallback);
      return { line, fallback, result: result ?? null };
    } catch (error) {
      return { line, fallback, error: error instanceof Error ? error.message : String(error) };
    }
  });
  const convert = CONVERT_CASES.map((c) => ({ ...c, expect: runConvert(c) }));
  return {
    schema: "s24-rpfm-tsv/1",
    notes: [
      "schemaSets: tableName -> versions of minimal columns. Every other DBField property is the default: default_value '' unless given, is_key false, is_filename false, is_reference [], description '', ca_order 0, is_bitwise 0, enum_values {}.",
      "convert cases: contents (content spec), fallback packed name (default db\\example_tables\\data__.tsv), source path text used in errors, schemas = which set.",
      "expect.kind: 'undefined' (not RPFM TSV), 'error' (message), or 'file' with name/version/rows and tableBytesBase64 = serializePackFileDataToBuffer of the converted file (the exact DB/Loc table bytes the pack writer would store).",
      "Row cells carry the intermediate fields too (type/val); non-finite numbers are written as strings and -0 as '-0'. 'metadata' cases freeze getRpfmTsvMetadata directly.",
    ],
    schemaSets,
    defaultFallback: FALLBACK_DEFAULT,
    defaultSource: SRC,
    metadata,
    convert,
  };
};
