import { expect, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";

/**
 * Proves, in suites that run unchanged on Node and on Rust, that the Rust command ran. `watchNativeCommands` wraps the
 * `commands()` of an adapter (`modFileActionsNative`, `launchIoNative`, ...) and records the name of every command
 * called while those commands are the native ones (`native: true`); `expectNativeRan(name)` then fails when the addon
 * is on and the command was never called. With `WHMM_NATIVE=off` both are no-ops, so the same test runs on Node.
 */
const ran: string[] = [];

type CommandHolder<T extends { native: boolean }> = { commands: () => T };

/** Spies on `holder.commands` and records the commands called through it (call it after the module is imported). */
export const watchNativeCommands = <T extends { native: boolean }>(holder: CommandHolder<T>) => {
  const original = holder.commands.bind(holder);
  vi.spyOn(holder, "commands").mockImplementation(() => {
    const real = original();
    return Object.fromEntries(
      Object.entries(real).map(([name, value]) => [
        name,
        typeof value === "function"
          ? (...args: unknown[]) => {
              if (real.native) ran.push(name);
              return (value as (...inner: unknown[]) => unknown)(...args);
            }
          : value,
      ]),
    ) as T;
  });
};

/** With the addon on, fails unless every named native command ran in this test. */
export const expectNativeRan = (...names: string[]) => {
  if (!getNativeBinding()) return;
  for (const name of names) expect(ran, `native command ${name} did not run`).toContain(name);
};

/** With the addon on, fails when a native command ran (a refused request must not touch the disk). */
export const expectNativeNotRan = () => {
  expect(ran).toEqual([]);
};

/** The native commands recorded since the last reset. */
export const declaredNativeRuns = () => [...ran];

export const resetNativeRuns = () => {
  ran.length = 0;
};
