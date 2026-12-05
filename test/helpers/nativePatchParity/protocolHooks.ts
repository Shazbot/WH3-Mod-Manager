import type { ChildProcess, SpawnOptions } from "node:child_process";

/**
 * Seams the test file wires into `vi.mock("child_process")` and `vi.mock("../src/utility/gameLaunch")`. They stay
 * pass-through (undefined) except while a protocol scenario runs.
 */
export const protocolHooks: {
  spawn?: (command: string, args: readonly string[], options: SpawnOptions) => ChildProcess;
  execFileSync?: (file: string, args: readonly string[], options: unknown) => unknown;
  findExecutable?: (command: string) => string | undefined;
  /** The real `child_process.spawn`, captured by the mock factory. */
  realSpawn?: (command: string, args: readonly string[], options: SpawnOptions) => ChildProcess;
} = {};
