import {
  createNativePatchFlowContribution,
  normalizeNativePatchFlowInputs,
  parseNativePatchFlowTemplate,
} from "../../../src/nativePatches/flowTemplate";
import { sha256Hex } from "./bytes";

export type Json = Record<string, any>;

export const encode = (value: unknown): Buffer => Buffer.from(JSON.stringify(value));
export const FAKE_TARGET = Buffer.from("parity target exe");
export const TARGET_SHA256 = sha256Hex(FAKE_TARGET);

/** A valid format 2 manifest (one 32-byte zero block) with the identity given. */
export const manifest = (
  id = "parity.feature",
  version = "1.0.0",
  extra: Json = {},
  formatVersion: 1 | 2 | 3 = 2,
): Json => ({
  format: "wh3-native-patch",
  format_version: formatVersion,
  package: { id, version, name: `Parity ${id}` },
  requires_loader: {
    min_version: "2.0.0",
    capabilities: [
      "blocks.v1",
      "fixups.v1",
      "win64-unwind.v1",
      "startup-activation.v1",
      ...(formatVersion >= 2 ? ["signatures.v2"] : []),
      ...(formatVersion === 3 ? ["table-parameters.v1"] : []),
    ],
  },
  target: {
    id: "game",
    filename: "Warhammer3.exe",
    machine: "amd64",
    ...(formatVersion === 1 ? { sha256: TARGET_SHA256 } : {}),
  },
  lifecycle: { apply: "startup", before: "game_initialization", change: "restart", lifetime: "process" },
  allocation_policy: { type: "module_window", module: "game", min_rva: "after_image", max_rva_exclusive: "0x80000000" },
  requires: [],
  conflicts: [],
  claims: [],
  blocks: [{ id: "state", size: 32, alignment: 16, protection: "rw", source: { zero: true } }],
  symbols: {},
  guards: [],
  writes: [],
  fixups: [],
  runtime_functions: [],
  ...(formatVersion >= 2 ? { signatures: [] } : {}),
  ...extra,
});

/** A manifest with a parameter block of `size` zero bytes and the given parameters. */
export const withParameters = (parameters: Json[], size = 64, id = "parity.params", version = "1.0.0"): Json =>
  manifest(id, version, {
    blocks: [{ id: "state", size, alignment: 16, protection: "rw", source: { zero: true } }],
    parameters,
  });

export const TEMPLATE_TABLE_PARAMETER = (capacity = 8): Json => ({
  id: "mapping_data",
  type: "table",
  capacity,
  columns: [
    { name: "flag", type: "ascii", max_bytes: 15 },
    { name: "unit_set", type: "ascii", max_bytes: 15 },
  ],
  count_at: { block: "state", offset: 0 },
  entries_at: { block: "state", offset: 4 },
});

/** A flow template (native patch format 3) with one grouped table input `mappings` and optional scalar inputs. */
export const template = (
  version = "1.0.0",
  options: {
    id?: string;
    maxRows?: number;
    capacity?: number;
    scalars?: Array<{ input: string; parameter: Json }>;
    blocks?: Json[];
    on_failure?: string;
    extraNativePatch?: Json;
    tables?: boolean;
    extraStateBytes?: number;
  } = {},
): Json => {
  const id = options.id ?? "parity.flow";
  const scalars = options.scalars ?? [];
  const capacity = options.capacity ?? 8;
  const tables = options.tables ?? true;
  const parameters = [
    ...(tables ? [TEMPLATE_TABLE_PARAMETER(capacity)] : []),
    ...scalars.map((scalar) => scalar.parameter),
  ];
  const stateSize = 4 + capacity * 32 + (options.extraStateBytes ?? 64);
  return {
    format: "wh3-native-patch-template",
    format_version: 1,
    template: { id, version, name: `Flow ${id}` },
    native_patch: {
      format: "wh3-native-patch",
      format_version: 3,
      ...(options.on_failure ? { on_failure: options.on_failure } : {}),
      package: { id, version, name: `Flow ${id}` },
      requires_loader: { min_version: "2.2.0", capabilities: ["blocks.v1", "table-parameters.v1"] },
      target: { id: "game", filename: "Warhammer3.exe", machine: "amd64" },
      lifecycle: { apply: "startup", before: "game_initialization", change: "restart", lifetime: "process" },
      allocation_policy: {
        type: "module_window",
        module: "game",
        min_rva: "after_image",
        max_rva_exclusive: "0x80000000",
      },
      requires: [],
      conflicts: [],
      claims: [],
      blocks: options.blocks ?? [
        { id: "state", size: stateSize, alignment: 4, protection: "rw", source: { zero: true } },
      ],
      symbols: {},
      signatures: [],
      guards: [],
      writes: [],
      fixups: [],
      runtime_functions: [],
      assets: [],
      parameters,
      ...(options.extraNativePatch ?? {}),
    },
    inputs: {
      scalars: scalars.map((scalar) => ({ id: scalar.input, parameter: scalar.parameter.id })),
      tables: tables
        ? [
            {
              id: "mappings",
              table_name: "Mappings",
              parameter: "mapping_data",
              max_rows: options.maxRows ?? capacity,
              group_by: "flag",
              value_column: "unit_set",
              provider_merge: "identical_by_group",
            },
          ]
        : [],
    },
  };
};

export const row = (flag: string, unit_set: string) => ({ flag, unit_set });

/** The bytes of a contribution file, built with the frozen TS helpers (the generator runs them; the result is stored). */
export const contribution = (
  root: Json,
  rows: Array<Record<string, unknown>>,
  nodeId: string,
  options: {
    scalars?: Record<string, unknown>;
    payloads?: Array<{ path: string; bytes: Buffer }>;
    sourcePack?: string;
    rawTemplate?: Buffer;
    tableInput?: string;
  } = {},
): Buffer => {
  const parsed = parseNativePatchFlowTemplate(options.rawTemplate ?? encode(root));
  return encode(
    createNativePatchFlowContribution({
      template: parsed,
      inputs: normalizeNativePatchFlowInputs(
        parsed,
        options.scalars ?? {},
        parsed.inputs.tables.length ? { mappings: rows } : {},
      ),
      provenance: {
        sourcePack: options.sourcePack ?? `${nodeId}.pack`,
        flowFile: `whmmflows/${nodeId}.json`,
        nodeId,
      },
      payloads: (options.payloads ?? []).map((payload) => ({
        path: payload.path,
        sha256: sha256Hex(payload.bytes),
        bytes: payload.bytes,
      })),
    }),
  );
};

export const CONTRIBUTION_ENTRY = "whmm_patch_contributions/v1/parity.wh3patchcontrib.json";
export const contributionEntry = (label: string) => `whmm_patch_contributions/v1/${label}.wh3patchcontrib.json`;
export const manifestEntry = (label: string) => `whmm_patches/${label}.wh3patch.json`;

/** A scalar input bound to a parameter placed after the table region of the default template (capacity 8). */
export const scalarInput = (
  input: string,
  parameter: Record<string, unknown>,
  slot = 0,
): { input: string; parameter: Json } => ({
  input,
  parameter: { id: input, at: { block: "state", offset: 260 + 4 * slot }, ...parameter },
});
