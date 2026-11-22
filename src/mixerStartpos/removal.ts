import * as fs from "fs";
import { isDeepStrictEqual } from "util";
import {
  removeFactionsFromStartpos,
  type RemoveFactionsFromStartposReport,
} from "../../tools/esf/src/edit/removeFactionsFromStartpos";
import { getNativeBinding, getNativeMode, type NativeBinding, type NativeMode } from "../native/loader";
import type { MixerStartposWorkerRequest } from "./types";

export interface StartposRemovalResult {
  removedCount: number;
  keptRegionOwners: string[];
}

export interface StartposRemovalDeps {
  /** Defaults to `getNativeMode()`. */
  mode?: NativeMode;
  /** Defaults to `getNativeBinding()` (never loaded when the mode is `off`). */
  binding?: NativeBinding | undefined;
  warn?: (message: string) => void;
}

const resultOf = (report: Pick<RemoveFactionsFromStartposReport, "removedKeys" | "keptRegionOwners">) => ({
  removedCount: report.removedKeys.length,
  keptRegionOwners: report.keptRegionOwners,
});

const runTypescript = async (request: MixerStartposWorkerRequest) => {
  const { buffer, report } = await removeFactionsFromStartpos(fs.readFileSync(request.inputPath), request.keys, {
    keepRegionOwners: true,
  });
  return { buffer, report };
};

const describe = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * Removes the keys from the startpos at `request.inputPath` and writes `request.outputPath`. Uses the Rust port when
 * the binding is loaded and `WHMM_NATIVE` is not `off`, falling back to the TypeScript implementation in this process
 * when the native call fails. `compare` runs both, warns about any difference in bytes or report, and keeps the
 * TypeScript output.
 */
export const removeStartposFactions = async (
  request: MixerStartposWorkerRequest,
  deps: StartposRemovalDeps = {},
): Promise<StartposRemovalResult> => {
  const mode = deps.mode ?? getNativeMode();
  const warn = deps.warn ?? ((message: string) => console.warn(message));
  const binding = mode === "off" ? undefined : "binding" in deps ? deps.binding : getNativeBinding();
  const options = { keepRegionOwners: true };

  if (binding && mode !== "compare") {
    try {
      const report = await binding.removeFactionsFromStartposFile(
        request.inputPath,
        request.outputPath,
        request.keys,
        options,
      );
      return resultOf(report);
    } catch (error) {
      warn(`Native startpos faction removal failed, using TypeScript: ${describe(error)}`);
    }
  }

  if (!binding || mode !== "compare") {
    const { buffer, report } = await runTypescript(request);
    fs.writeFileSync(request.outputPath, buffer);
    return resultOf(report);
  }

  // compare: run both, keep the TypeScript output.
  const nativePath = `${request.outputPath}.native`;
  let native: Awaited<ReturnType<NativeBinding["removeFactionsFromStartposFile"]>> | undefined;
  let nativeError: unknown;
  try {
    native = await binding.removeFactionsFromStartposFile(request.inputPath, nativePath, request.keys, options);
  } catch (error) {
    nativeError = error;
  }
  let typescript: Awaited<ReturnType<typeof runTypescript>> | undefined;
  let typescriptError: unknown;
  try {
    typescript = await runTypescript(request);
  } catch (error) {
    typescriptError = error;
  }
  try {
    if (native && typescript) {
      if (!fs.readFileSync(nativePath).equals(typescript.buffer)) warn("Startpos faction removal: native output bytes differ from TypeScript.");
      if (!isDeepStrictEqual(native, typescript.report)) warn("Startpos faction removal: native report differs from TypeScript.");
    } else if (nativeError && !typescriptError) {
      warn(`Startpos faction removal: native failed but TypeScript succeeded: ${describe(nativeError)}`);
    } else if (!nativeError && typescriptError) {
      warn(`Startpos faction removal: TypeScript failed but native succeeded: ${describe(typescriptError)}`);
    } else if (describe(nativeError) !== describe(typescriptError)) {
      warn(`Startpos faction removal: error text differs. native: ${describe(nativeError)}; TypeScript: ${describe(typescriptError)}`);
    }
  } finally {
    fs.rmSync(nativePath, { force: true });
  }
  if (!typescript) throw typescriptError;
  fs.writeFileSync(request.outputPath, typescript.buffer);
  return resultOf(typescript.report);
};
