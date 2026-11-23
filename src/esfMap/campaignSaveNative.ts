import * as fs from "fs";
import { isDeepStrictEqual } from "util";
import { applyCampaignEdits, extractCampaignState, openEsfBuffer, parseEsfDocument } from "../../tools/esf/src";
import { getNativeBinding, getNativeMode, type NativeBinding, type NativeMode } from "../native/loader";
import type { CampaignSaveEdits } from "./campaignSaveTypes";

/** What `campaignSaveWorker` answers with, minus `ok`. */
export interface CampaignSaveReadResult {
  campaignKey: string | null;
  /** `JSON.stringify({ regions, faction_to_chars })`. */
  text: string;
  warnings: string[];
}

/** What `campaignSaveWriteWorker` answers with, minus `ok`. */
export interface CampaignSaveWriteResult {
  applied: string[];
  skipped: string[];
}

export interface CampaignSaveNativeDeps {
  /** Defaults to `getNativeMode()`. */
  mode?: NativeMode;
  /** Defaults to `getNativeBinding()` (never loaded when the mode is `off`). */
  binding?: NativeBinding | undefined;
  warn?: (message: string) => void;
}

const describe = (error: unknown) => (error instanceof Error ? error.message : String(error));

const resolve = (deps: CampaignSaveNativeDeps) => ({
  mode: deps.mode ?? getNativeMode(),
  warn: deps.warn ?? ((message: string) => console.warn(message)),
  binding: (deps.mode ?? getNativeMode()) === "off" ? undefined : "binding" in deps ? deps.binding : getNativeBinding(),
});

type State = ReturnType<typeof extractCampaignState>;

const readTypescript = (filePath: string, resourceBySlotTemplate: Record<string, string> | undefined): State => {
  const buffer = openEsfBuffer(fs.readFileSync(filePath)).buffer;
  return extractCampaignState(buffer, parseEsfDocument(buffer), { resourceBySlotTemplate });
};

const resultOf = (state: State): CampaignSaveReadResult => ({
  campaignKey: state.campaignKey,
  text: JSON.stringify({ regions: state.regions, faction_to_chars: state.faction_to_chars }),
  warnings: state.warnings,
});

const readNative = async (
  binding: NativeBinding,
  filePath: string,
  resourceBySlotTemplate: Record<string, string> | undefined,
): Promise<State> =>
  JSON.parse(
    await binding.readCampaignStateFile(filePath, resourceBySlotTemplate ? JSON.stringify(resourceBySlotTemplate) : null),
  ) as State;

/**
 * Extracts the campaign state of a save or startpos. Uses the Rust port when the binding is loaded and `WHMM_NATIVE`
 * is not `off`, falling back to the TypeScript implementation in this process when the native call fails. `compare`
 * runs both, warns about any difference in the state, and keeps the TypeScript result.
 */
export const readCampaignSaveState = async (
  filePath: string,
  resourceBySlotTemplate: Record<string, string> | undefined,
  deps: CampaignSaveNativeDeps = {},
): Promise<CampaignSaveReadResult> => {
  const { mode, warn, binding } = resolve(deps);

  if (binding && mode !== "compare") {
    try {
      return resultOf(await readNative(binding, filePath, resourceBySlotTemplate));
    } catch (error) {
      warn(`Native campaign save read failed, using TypeScript: ${describe(error)}`);
    }
  }
  if (!binding || mode !== "compare") return resultOf(readTypescript(filePath, resourceBySlotTemplate));

  let native: State | undefined;
  let nativeError: unknown;
  try {
    native = await readNative(binding, filePath, resourceBySlotTemplate);
  } catch (error) {
    nativeError = error;
  }
  let typescript: State | undefined;
  let typescriptError: unknown;
  try {
    typescript = readTypescript(filePath, resourceBySlotTemplate);
  } catch (error) {
    typescriptError = error;
  }
  if (native && typescript) {
    if (!isDeepStrictEqual(native, typescript)) warn("Campaign save read: native state differs from TypeScript.");
  } else if (nativeError && !typescriptError) {
    warn(`Campaign save read: native failed but TypeScript succeeded: ${describe(nativeError)}`);
  } else if (!nativeError && typescriptError) {
    warn(`Campaign save read: TypeScript failed but native succeeded: ${describe(typescriptError)}`);
  } else if (describe(nativeError) !== describe(typescriptError)) {
    warn(`Campaign save read: error text differs. native: ${describe(nativeError)}; TypeScript: ${describe(typescriptError)}`);
  }
  if (!typescript) throw typescriptError;
  return resultOf(typescript);
};

/**
 * `edits` as the JSON the Rust port reads. `JSON.stringify` alone would turn `undefined` ownership targets into missing
 * keys (TypeScript treats them like `null`) and non-finite numbers into `null` (TypeScript keeps them as numbers); those
 * become `null` / the number's string, which the port coerces the same way.
 */
export const campaignEditsToJson = (edits: CampaignSaveEdits): string =>
  JSON.stringify(
    edits.ownership
      ? { ...edits, ownership: Object.fromEntries(Object.entries(edits.ownership).map(([key, owner]) => [key, owner ?? null])) }
      : edits,
    (_key, value) => (typeof value === "number" && !Number.isFinite(value) ? String(value) : value),
  );

const writeTypescript = async (sourcePath: string, edits: CampaignSaveEdits) => {
  const result = await applyCampaignEdits(fs.readFileSync(sourcePath), edits);
  return { buffer: result.buffer, result: { applied: result.applied, skipped: result.skipped } };
};

/**
 * Applies the edits to the save at `sourcePath` and writes `outputPath`. Same native / fallback / compare policy as
 * {@link readCampaignSaveState}; `compare` also checks the output bytes and keeps the TypeScript output.
 */
export const writeCampaignSaveEdits = async (
  sourcePath: string,
  outputPath: string,
  edits: CampaignSaveEdits,
  deps: CampaignSaveNativeDeps = {},
): Promise<CampaignSaveWriteResult> => {
  const { mode, warn, binding } = resolve(deps);

  if (binding && mode !== "compare") {
    try {
      return JSON.parse(
        await binding.applyCampaignEditsFile(sourcePath, outputPath, campaignEditsToJson(edits)),
      ) as CampaignSaveWriteResult;
    } catch (error) {
      warn(`Native campaign save write failed, using TypeScript: ${describe(error)}`);
    }
  }
  if (!binding || mode !== "compare") {
    const { buffer, result } = await writeTypescript(sourcePath, edits);
    fs.writeFileSync(outputPath, buffer);
    return result;
  }

  const nativePath = `${outputPath}.native`;
  let native: CampaignSaveWriteResult | undefined;
  let nativeError: unknown;
  try {
    native = JSON.parse(
      await binding.applyCampaignEditsFile(sourcePath, nativePath, campaignEditsToJson(edits)),
    ) as CampaignSaveWriteResult;
  } catch (error) {
    nativeError = error;
  }
  let typescript: Awaited<ReturnType<typeof writeTypescript>> | undefined;
  let typescriptError: unknown;
  try {
    typescript = await writeTypescript(sourcePath, edits);
  } catch (error) {
    typescriptError = error;
  }
  try {
    if (native && typescript) {
      if (!fs.readFileSync(nativePath).equals(typescript.buffer)) warn("Campaign save write: native output bytes differ from TypeScript.");
      if (!isDeepStrictEqual(native, typescript.result)) warn("Campaign save write: native result differs from TypeScript.");
    } else if (nativeError && !typescriptError) {
      warn(`Campaign save write: native failed but TypeScript succeeded: ${describe(nativeError)}`);
    } else if (!nativeError && typescriptError) {
      warn(`Campaign save write: TypeScript failed but native succeeded: ${describe(typescriptError)}`);
    } else if (describe(nativeError) !== describe(typescriptError)) {
      warn(`Campaign save write: error text differs. native: ${describe(nativeError)}; TypeScript: ${describe(typescriptError)}`);
    }
  } finally {
    fs.rmSync(nativePath, { force: true });
  }
  if (!typescript) throw typescriptError;
  fs.writeFileSync(outputPath, typescript.buffer);
  return typescript.result;
};
