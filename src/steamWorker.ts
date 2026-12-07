import { spawn, fork, type ChildProcess, type ForkOptions } from "child_process";
import { EventEmitter } from "events";
import fs from "fs";
import path from "path";

import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import { toBackendCommandError, type Commands } from "./backend/client";
import { getNativeBinding } from "./native/loader";

export interface SteamWorkerChild extends EventEmitter {
  kill(signal?: NodeJS.Signals | number): boolean;
}

const intentionallyTerminatedWorkers = new WeakSet<SteamWorkerChild>();
const STEAM_WORKER_FAILURE_LOG_WINDOW_MS = 60_000;

type SteamWorkerFailureLogger = Pick<Console, "error" | "warn">;

type SteamWorkerFailureLogState = {
  message: string;
  details?: unknown;
  suppressedCount: number;
  timer: NodeJS.Timeout;
};

/** Coalesces repeated failures from a broken Steam IPC session without hiding the first failure. */
export const createSteamWorkerFailureReporter = (
  logger: SteamWorkerFailureLogger = console,
  windowMs = STEAM_WORKER_FAILURE_LOG_WINDOW_MS,
) => {
  const states = new Map<string, SteamWorkerFailureLogState>();

  const flush = (key: string) => {
    const state = states.get(key);
    if (!state) return;
    clearTimeout(state.timer);
    states.delete(key);
    if (state.suppressedCount === 0) return;

    logger.warn(`${state.message} Repeated failure; suppressed ${state.suppressedCount} duplicate report(s).`, {
      key,
      details: state.details,
    });
  };

  const report = (key: string, message: string, details?: unknown) => {
    const existing = states.get(key);
    if (existing) {
      existing.suppressedCount += 1;
      return;
    }

    const timer = setTimeout(() => flush(key), windowMs);
    timer.unref?.();
    states.set(key, { message, details, suppressedCount: 0, timer });
    logger.error(message, details);
  };

  const dispose = () => {
    for (const state of states.values()) clearTimeout(state.timer);
    states.clear();
  };

  return { report, flush, dispose };
};

const reportSteamWorkerFailure = createSteamWorkerFailureReporter();

export const isUnexpectedSteamWorkerExit = (
  code: number | null,
  signal: NodeJS.Signals | null,
  intentionallyTerminated: boolean,
) => !intentionallyTerminated && (code !== 0 || signal !== null);

/** Marks a Steam worker as intentionally terminated before sending it a signal. */
export const terminateSteamWorker = (child: SteamWorkerChild, signal: NodeJS.Signals | number = "SIGTERM") => {
  intentionallyTerminatedWorkers.add(child);
  try {
    const didSignal = child.kill(signal);
    if (!didSignal) intentionallyTerminatedWorkers.delete(child);
    return didSignal;
  } catch (error) {
    intentionallyTerminatedWorkers.delete(child);
    throw error;
  }
};

/** The sidecar and the Steam API library beside it, per platform; `undefined` where no sidecar is built. */
const SIDECAR_FILES: Partial<Record<string, { folder: string; executable: string; dll: string }>> = {
  "win32-x64": { folder: "win64", executable: "whmm-steam.exe", dll: "steam_api64.dll" },
  "linux-x64": { folder: "linux64", executable: "whmm-steam", dll: "libsteam_api.so" },
};

export const resolveSteamWorkerPaths = (
  mainDirectory = __dirname,
  platform: NodeJS.Platform = process.platform,
  arch: string = process.arch,
) => {
  const files = SIDECAR_FILES[`${platform}-${arch}`] ?? SIDECAR_FILES["win32-x64"]!;
  const steamworksDirectory = path.resolve(mainDirectory, "../steamworks/dist", files.folder);
  return {
    executable: path.join(steamworksDirectory, files.executable),
    dll: path.join(steamworksDirectory, files.dll),
  };
};

export const shouldUseSteamSidecar = (
  env: NodeJS.ProcessEnv,
  platform: NodeJS.Platform,
  arch: string,
  executableExists: boolean,
  dllExists: boolean,
) =>
  env.WHMM_STEAM_WORKER !== "node" &&
  SIDECAR_FILES[`${platform}-${arch}`] !== undefined &&
  executableExists &&
  dllExists;

const reportProtocolFailure = (
  reporter: ReturnType<typeof createSteamWorkerFailureReporter>,
  modulePath: string,
  line: string,
  error: unknown,
) => {
  reporter.report(`protocol:${modulePath}`, `Steam sidecar sent an invalid message (${modulePath}):`, {
    line: line.slice(0, 512),
    error,
  });
};

/** Converts the sidecar's JSONL stdout into the message events existing main-process callers consume. */
export const adaptSteamSidecarChild = (
  process: ChildProcess,
  modulePath: string,
  reporter = reportSteamWorkerFailure,
): SteamWorkerChild => {
  const adapter = new EventEmitter();
  let pending: Buffer<ArrayBufferLike> = Buffer.alloc(0);
  let closeSeen = false;

  const receiveLine = (bytes: Buffer) => {
    const lineBytes = bytes.at(-1) === 0x0d ? bytes.subarray(0, -1) : bytes;
    if (lineBytes.length === 0) return;
    const line = lineBytes.toString("utf8");
    let message: unknown;
    try {
      const envelope: unknown = JSON.parse(line);
      if (typeof envelope !== "object" || envelope === null || !Object.hasOwn(envelope, "msg")) {
        throw new Error('expected a JSON object with a "msg" field');
      }
      message = (envelope as { msg: unknown }).msg;
    } catch (error) {
      reportProtocolFailure(reporter, modulePath, line, error);
      return;
    }
    adapter.emit("message", message);
  };

  process.stdout?.on("data", (chunk: Buffer | string) => {
    const bytes = typeof chunk === "string" ? Buffer.from(chunk) : chunk;
    pending = pending.length === 0 ? bytes : Buffer.concat([pending, bytes]);
    let newline = pending.indexOf(0x0a);
    while (newline >= 0) {
      receiveLine(pending.subarray(0, newline));
      pending = pending.subarray(newline + 1);
      newline = pending.indexOf(0x0a);
    }
  });

  process.on("error", (error) => adapter.emit("error", error));
  process.once("close", (code, signal) => {
    if (closeSeen) return;
    closeSeen = true;
    if (pending.length > 0) receiveLine(pending);
    pending = Buffer.alloc(0);
    adapter.emit("exit", code, signal);
  });

  const childLike = adapter as SteamWorkerChild;
  childLike.kill = (signal?: NodeJS.Signals | number) => process.kill(signal);
  return childLike;
};

/** What the backend-run sidecar needs; tests replace `steamWorkerNative.commands`. */
export type SteamWorkerNativeCommands = {
  steamWorkerRun: Commands["steamWorkerRun"];
  subscribe: typeof subscribeBackendEvents;
  cancel: (requestId: string) => void;
};

export const steamWorkerNative: { commands: () => SteamWorkerNativeCommands | undefined } = {
  commands: () => {
    if (!getNativeBinding()) return undefined;
    return {
      steamWorkerRun: createMainCommands().steamWorkerRun,
      subscribe: subscribeBackendEvents,
      cancel: (requestId) => getMainBackend().cancel(requestId),
    };
  },
};

let nativeRunSequence = 0;

/** The backend's rejection as an Error with its `code`; a spawn failure keeps Node's errno `code` (`ENOENT`). */
const nativeWorkerError = (error: unknown): Error & { code?: string } => {
  const failure = toBackendCommandError(error);
  const result = new Error(failure.message) as Error & { code?: string };
  result.code =
    failure.code === "SPAWN_FAILED" ? (/\b(E[A-Z]+)$/.exec(failure.message)?.[1] ?? failure.code) : failure.code;
  return result;
};

/**
 * Runs the sidecar through the backend's `steam_worker_run` (S13) and exposes it as the child callers know:
 * `message` per envelope, `exit(code, signal)` after the last message, `error` when it cannot start (followed by
 * `exit(null, null)`, as a failed spawn closed before). `kill` cancels the request; Rust kills the child and the
 * exit reports the requested signal.
 */
export const createNativeSteamWorkerChild = (
  executable: string,
  args: string[],
  commands: SteamWorkerNativeCommands,
  reporter = reportSteamWorkerFailure,
): SteamWorkerChild => {
  const adapter = new EventEmitter();
  const requestId = `steam-worker-${(nativeRunSequence += 1)}`;
  let finished = false;
  let killSignal: NodeJS.Signals | undefined;

  const unsubscribe = commands.subscribe((name, payloadJson) => {
    if (name !== "steam_worker_message" && name !== "steam_worker_protocol_error") return;
    const payload = JSON.parse(payloadJson) as { requestId: string; msgJson?: string; line?: string; error?: string };
    if (payload.requestId !== requestId) return;
    if (name === "steam_worker_message") {
      adapter.emit("message", JSON.parse(payload.msgJson ?? "null"));
    } else {
      reportProtocolFailure(reporter, executable, payload.line ?? "", payload.error);
    }
  });

  const finish = (emit: () => void) => {
    finished = true;
    unsubscribe();
    emit();
  };

  const units = Array.from({ length: executable.length }, (_, index) => executable.charCodeAt(index));
  commands.steamWorkerRun({ executableUnits: units, args }, requestId).then(
    (exit) => finish(() => adapter.emit("exit", exit.code, exit.signal)),
    (error: unknown) => {
      const failure = nativeWorkerError(error);
      if (failure.code === "CANCELLED") {
        finish(() => adapter.emit("exit", null, killSignal ?? "SIGTERM"));
        return;
      }
      finish(() => {
        adapter.emit("error", failure);
        adapter.emit("exit", null, null);
      });
    },
  );

  const childLike = adapter as SteamWorkerChild;
  childLike.kill = (signal?: NodeJS.Signals | number) => {
    if (finished) return false;
    killSignal = typeof signal === "string" ? signal : "SIGTERM";
    commands.cancel(requestId);
    return true;
  };
  return childLike;
};

const trackSteamWorkerFailure = (child: SteamWorkerChild, modulePath: string) => {
  let reportedStartError = false;
  child.once("error", (error) => {
    reportedStartError = true;
    reportSteamWorkerFailure.report(`start:${modulePath}`, `Steam worker failed to start (${modulePath}):`, error);
  });
  child.once("exit", (code, signal) => {
    const intentionallyTerminated = intentionallyTerminatedWorkers.delete(child);
    if (!reportedStartError && isUnexpectedSteamWorkerExit(code, signal, intentionallyTerminated)) {
      reportSteamWorkerFailure.report(
        `exit:${modulePath}:${code}:${signal}`,
        `Steam worker exited unexpectedly (${modulePath})`,
        { code, signal },
      );
    }
  });
  return child;
};

/**
 * Starts a Steam worker without changing the existing child message/exit API: the sidecar through the backend when
 * the addon is loaded, the sidecar through `spawn` when it is not, and `sub.js` where there is no sidecar or
 * `WHMM_STEAM_WORKER=node`.
 */
/** The sidecar of this platform when it is built and not overridden by `WHMM_STEAM_WORKER=node`. */
export const findSteamSidecar = () => {
  const paths = resolveSteamWorkerPaths();
  const useSidecar = shouldUseSteamSidecar(
    process.env,
    process.platform,
    process.arch,
    fs.existsSync(paths.executable),
    fs.existsSync(paths.dll),
  );
  return useSidecar ? paths : undefined;
};

export const forkSteamWorker = (modulePath: string, args: string[], options: ForkOptions = {}): SteamWorkerChild => {
  const paths = findSteamSidecar();
  if (!paths) return trackSteamWorkerFailure(fork(modulePath, args, options), modulePath);

  const native = steamWorkerNative.commands();
  if (native) {
    return trackSteamWorkerFailure(createNativeSteamWorkerChild(paths.executable, args, native), paths.executable);
  }

  const env =
    process.platform === "linux"
      ? {
          ...(options.env ?? process.env),
          LD_LIBRARY_PATH: [path.dirname(paths.executable), (options.env ?? process.env).LD_LIBRARY_PATH]
            .filter(Boolean)
            .join(":"),
        }
      : options.env;
  const child = spawn(paths.executable, args, {
    cwd: options.cwd,
    env,
    windowsHide: true,
    stdio: ["ignore", "pipe", "inherit"],
  });
  return trackSteamWorkerFailure(adaptSteamSidecarChild(child, paths.executable), paths.executable);
};
