import { readFileSync } from "node:fs";
import path from "node:path";

import { bytesOf } from "../bytes";
import { contributionEntry, encode, FAKE_TARGET, manifest, manifestEntry, type Json } from "../manifests";
import type { Bytes, PackEntrySpec, PackSpec, PlannerInput, RuntimeContributionSpec } from "../types";

export const RUN_ID = "run-parity-0001";

export const lz4Fixture = (kind: "plain" | "checksummed"): Buffer =>
  Buffer.from(
    (
      JSON.parse(
        readFileSync(path.join(__dirname, "..", "..", "..", "fixtures", "nativePatchManifestLz4Frames.json"), "utf8"),
      ) as Record<string, string>
    )[kind],
    "base64",
  );

export type DataLike = Buffer | string | Bytes;
const toBytes = (data: DataLike): Bytes => (typeof data === "string" || Buffer.isBuffer(data) ? bytesOf(data) : data);

/** A pack entry: name and stored bytes. `extra` may override fields (for example `data` with compressed bytes). */
export const e = (name: string, data: DataLike, extra: Partial<PackEntrySpec> = {}): PackEntrySpec => ({
  name,
  data: toBytes(data),
  ...extra,
});
export const mf = (label: string, value: Json, extra: Partial<PackEntrySpec> = {}) =>
  e(manifestEntry(label), encode(value), extra);
export const ct = (label: string, bytes: Buffer, extra: Partial<PackEntrySpec> = {}) =>
  e(contributionEntry(label), bytes, extra);

export type PackDraft = Omit<PackSpec, "priority"> & { priority?: number };
export const pk = (
  id: string,
  entries: PackEntrySpec[],
  options: Partial<Omit<PackDraft, "id" | "entries">> = {},
): PackDraft => ({
  id,
  fileName: options.fileName ?? `${id}.pack`,
  format: options.format ?? "pack",
  ...options,
  entries,
});

export interface FixtureOptions {
  /** Pack ids in launch order; default: every pack in the order given. */
  enabled?: string[];
  effective?: Array<{ pack: string; priority: number }>;
  runtime?: RuntimeContributionSpec[];
  /** `null`: no target file; default: the fake target. */
  target?: Bytes | null;
  requiresAddon?: boolean;
  windowsOnly?: boolean;
  acceptedDifferences?: string[];
  notes?: string;
}

export const fixtures: PlannerInput[] = [];

/** Registers a planner fixture. A pack without an explicit `priority` gets its position in the enabled list, as `startGame` assigns it. */
export const fx = (
  name: string,
  covers: string[],
  description: string,
  packs: PackDraft[],
  options: FixtureOptions = {},
) => {
  const enabled = options.enabled ?? packs.map((p) => p.id);
  const positioned: PackSpec[] = packs.map((spec) => ({
    ...spec,
    priority: spec.priority ?? Math.max(0, enabled.indexOf(spec.id)),
  }));
  fixtures.push({
    kind: "planner",
    name: `planner-${name}`,
    description,
    covers: ["fn:buildNativePatchLaunchPlan", ...covers],
    runId: RUN_ID,
    ...(options.target === null ? {} : { target: options.target ?? bytesOf(FAKE_TARGET) }),
    packs: positioned,
    enabled,
    ...(options.effective ? { effective: options.effective } : {}),
    ...(options.runtime ? { runtimeContributions: options.runtime } : {}),
    ...(options.requiresAddon ? { requiresAddon: true } : {}),
    ...(options.windowsOnly ? { windowsOnly: true } : {}),
    ...(options.acceptedDifferences ? { acceptedDifferences: options.acceptedDifferences } : {}),
    ...(options.notes ? { notes: options.notes } : {}),
  });
};

export const ok = (id = "parity.ok", extra: Json = {}) => manifest(id, "1.0.0", extra);
export const warn = (id: string, extra: Json = {}) => manifest(id, "1.0.0", { on_failure: "warn", ...extra });
export const missingAsset = (id: string, policy?: "warn" | "silent" | "abort", extra: Json = {}) =>
  manifest(id, "1.0.0", {
    ...(policy ? { on_failure: policy } : {}),
    assets: [
      { id: "a", virtual_path: "script/missing.lua", sha256: "00".repeat(32), type: "pack_entry", required: true },
    ],
    ...extra,
  });
/** A manifest that fails validation but still has a valid id and version (for warn/silent). */
export const broken = (id: string, policy: "warn" | "silent" | undefined, version = "1.0.0") => ({
  ...manifest(id, version, policy ? { on_failure: policy } : {}),
  unknown_field: true,
});
export const named = (id: string, version: string, name: string, extra: Json = {}): Json => ({
  ...manifest(id, version, extra),
  package: { id, version, name },
});
