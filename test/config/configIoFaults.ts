// Fault injection for the config file I/O tests, in both modes: with the addon off the Node fs calls are spied, with
// the addon on the native commands are wrapped (the filesystem steps inside Rust are covered by its unit tests).
// `src/config/appConfigIo` is imported lazily: a test may call `vi.resetModules()` between runs.
import * as fsSync from "node:fs";
import { vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";

export const nativeActive = () => getNativeBinding() !== undefined;
export const simulated = (code: string) => Object.assign(new Error(`${code}: simulated`), { code });

const unitsToString = (units: number[]) => String.fromCharCode(...units);

type Step = "open" | "writeFile" | "sync" | "rename";
export interface WriteFaults {
  /** Attempts that reached the target (failing or not). */
  attempts: number;
  failures: number;
}

const wrapNative = async (override: (real: Awaited<ReturnType<typeof realCommands>>) => Record<string, unknown>) => {
  const { configIoNative } = await import("../../src/config/appConfigIo");
  const real = await realCommands();
  vi.spyOn(configIoNative, "commands").mockImplementation(() => ({ ...real, ...override(real) }) as never);
};

const realCommands = async () => {
  const { createMainCommands } = await import("../../src/backend/main");
  return createMainCommands();
};

/** Reading `file` fails with `code`: an unreadable result in Node, an unreadable result from Rust when native. */
export const injectReadFailure = async (file: string, code: string) => {
  if (nativeActive()) {
    await wrapNative((real) => ({
      configReadFile: async (args: { pathUnits: number[] }) =>
        unitsToString(args.pathUnits) === file
          ? { status: "unreadable", code, message: `${code}: simulated` }
          : real.configReadFile(args),
    }));
    return;
  }
  const realRead = fsSync.promises.readFile;
  vi.spyOn(fsSync.promises, "readFile").mockImplementation(((p: string, ...rest: never[]) =>
    String(p) === file
      ? Promise.reject(simulated(code))
      : (realRead as (...a: unknown[]) => Promise<unknown>)(p, ...rest)) as never);
};

/** The backend call itself rejects (not a file problem). Native only. */
export const injectReadRejection = async (message = "backend exploded") => {
  await wrapNative(() => ({
    configReadFile: async () => {
      throw new Error(message);
    },
  }));
};

/** Backups (`copyFile` / `configCopyIfAbsent`) fail with `code`. */
export const injectCopyFailure = async (code: string) => {
  if (nativeActive()) {
    await wrapNative(() => ({
      configCopyIfAbsent: async () => {
        throw simulated(code);
      },
    }));
    return;
  }
  vi.spyOn(fsSync.promises, "copyFile").mockRejectedValue(simulated(code));
};

/**
 * Writes of `target` fail `faults.failures` times at `step` (Node) or as a failed result from Rust (native), then
 * behave normally. `faults.attempts` counts the attempts that reached `target`. `rejects` makes a native failure a
 * rejected command instead of an error result.
 */
export const injectWriteFailure = async (
  target: string,
  step: Step,
  faults: WriteFaults,
  options: { rejects?: boolean } = {},
) => {
  const shouldFail = () => faults.failures-- > 0;
  if (nativeActive()) {
    await wrapNative((real) => ({
      configWriteFile: async (args: { pathUnits: number[]; text: string }) => {
        if (unitsToString(args.pathUnits) !== target) return real.configWriteFile(args);
        faults.attempts++;
        if (!shouldFail()) return real.configWriteFile(args);
        if (options.rejects) throw simulated("EBUSY");
        return { status: "error", code: "ENOSPC", message: "ENOSPC: simulated" };
      },
    }));
    return;
  }
  const realOpen = fsSync.promises.open;
  const realRename = fsSync.promises.rename;
  if (step === "rename") {
    vi.spyOn(fsSync.promises, "rename").mockImplementation((async (from: string, to: string) => {
      if (String(to) === target) {
        faults.attempts++;
        if (shouldFail()) throw simulated("EBUSY");
      }
      return realRename(from, to);
    }) as never);
    return;
  }
  vi.spyOn(fsSync.promises, "open").mockImplementation((async (...args: unknown[]) => {
    const handle = await (realOpen as (...a: unknown[]) => Promise<fsSync.promises.FileHandle>)(...args);
    // only the target's temp file fails; other files (the version backup) are best effort and must not hide a failure
    if (!String(args[0]).startsWith(`${target}.`)) return handle;
    faults.attempts++;
    if (step === "open") {
      if (shouldFail()) {
        await handle.close();
        throw simulated("EACCES");
      }
      return handle;
    }
    const original = handle[step].bind(handle) as (...a: unknown[]) => Promise<unknown>;
    (handle as unknown as Record<string, unknown>)[step] = async (...a: unknown[]) => {
      if (shouldFail()) throw simulated("ENOSPC");
      return original(...a);
    };
    return handle;
  }) as never);
};
