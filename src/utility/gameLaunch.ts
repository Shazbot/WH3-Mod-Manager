import { execFileSync, spawn, type ChildProcess } from "child_process";
import * as fs from "fs";
import * as nodePath from "path";
import { launchIoNative, nativeError, type LaunchIoCommands, rethrowNativeError, toUtf16Units } from "./launchIoNative";

/**
 * Finds an executable by name on PATH. statSync follows symlinks, so a symlinked launcher still
 * counts, but a directory of that name does not. The search path is a parameter rather than read
 * from the environment inside the loop, so callers and tests can search a path of their choosing.
 */
export const findExecutableOnPath = (command: string, searchPath = process.env.PATH ?? ""): string | undefined => {
  for (const directory of searchPath.split(nodePath.delimiter)) {
    if (!directory) continue;
    const candidate = nodePath.join(directory, command);
    try {
      if (!fs.statSync(candidate).isFile()) continue;
      fs.accessSync(candidate, fs.constants.X_OK);
      return candidate;
    } catch {
      // Try the next PATH entry.
    }
  }
  return undefined;
};

export type GameLaunchRequest = {
  gameExecutablePath: string;
  steamId: string;
  /** Name of the file listing the mods for the game to load, used_mods.txt or my_mods.txt. */
  modListFileName: string;
  saveName?: string;
  platform?: NodeJS.Platform;
  /** Injectable so the launcher choice can be exercised without touching the real PATH. */
  findExecutable?: (command: string) => string | undefined;
  /** Injectable probe for package-manager front ends such as Flatpak and Snap. */
  isLauncherAvailable?: (launcher: LinuxLauncher, executable: string) => boolean;
};

export type GameLaunchResolution =
  | { kind: "launch"; command: string; args: string[] }
  | { kind: "error"; message: string };

export type LinuxLauncher = "steam" | "flatpak" | "snap" | "protontricks-launch";
export type GameLauncher = "direct" | LinuxLauncher;
export type GameLaunchCommand = { launcher: GameLauncher; command: string; args: string[] };
export type GameLaunchPlan = { kind: "launch"; candidates: GameLaunchCommand[] } | { kind: "error"; message: string };

export const NO_LINUX_LAUNCHER_MESSAGE =
  "Unable to launch the game: no usable native, Flatpak, Snap, or Protontricks Steam launcher was found.";

/** Confirms that a package-manager executable actually has Steam installed beneath it. */
export const isLinuxLauncherAvailable = (launcher: LinuxLauncher, executable: string): boolean => {
  if (launcher === "steam" || launcher === "protontricks-launch") return true;

  try {
    if (launcher === "flatpak") {
      execFileSync(executable, ["info", "com.valvesoftware.Steam"], { stdio: "ignore", timeout: 3000 });
    } else {
      execFileSync(executable, ["list", "steam"], { stdio: "ignore", timeout: 3000 });
    }
    return true;
  } catch {
    return false;
  }
};

/**
 * The arguments the game itself takes. These stay separate argv values: the semicolons are game
 * arguments, and a shell would read them as command separators and drop everything after them.
 */
export const buildGameLaunchArguments = (modListFileName: string, saveName?: string) => [
  ...(saveName ? ["game_startup_mode", "campaign_load", saveName, ";"] : []),
  `${modListFileName};`,
];

/**
 * Decides what to run to start the game, without running it. On Linux the game is a Windows binary
 * that needs Steam's Proton configuration, so it is started through whichever Steam front end this
 * system actually has rather than executed directly.
 */
export const resolveGameLaunchPlan = ({
  gameExecutablePath,
  steamId,
  modListFileName,
  saveName,
  platform = process.platform,
  findExecutable = findExecutableOnPath,
  isLauncherAvailable = isLinuxLauncherAvailable,
}: GameLaunchRequest): GameLaunchPlan => {
  const gameArgs = buildGameLaunchArguments(modListFileName, saveName);

  if (platform !== "linux") {
    return {
      kind: "launch",
      candidates: [{ launcher: "direct", command: gameExecutablePath, args: gameArgs }],
    };
  }

  const candidates: GameLaunchCommand[] = [];

  const steamCommand = findExecutable("steam");
  if (steamCommand && isLauncherAvailable("steam", steamCommand)) {
    candidates.push({ launcher: "steam", command: steamCommand, args: ["-applaunch", steamId, ...gameArgs] });
  }

  // Flatpak Steam does not necessarily expose a `steam` executable to native applications.
  const flatpakCommand = findExecutable("flatpak");
  if (flatpakCommand && isLauncherAvailable("flatpak", flatpakCommand)) {
    candidates.push({
      launcher: "flatpak",
      command: flatpakCommand,
      args: ["run", "com.valvesoftware.Steam", "-applaunch", steamId, ...gameArgs],
    });
  }

  const snapCommand = findExecutable("snap");
  if (snapCommand && isLauncherAvailable("snap", snapCommand)) {
    candidates.push({
      launcher: "snap",
      command: snapCommand,
      args: ["run", "steam", "-applaunch", steamId, ...gameArgs],
    });
  }

  // Protontricks remains a fallback for systems where no Steam CLI is on PATH.
  const protontricksCommand = findExecutable("protontricks-launch");
  if (protontricksCommand && isLauncherAvailable("protontricks-launch", protontricksCommand)) {
    candidates.push({
      launcher: "protontricks-launch",
      command: protontricksCommand,
      args: ["--cwd-app", "--appid", steamId, gameExecutablePath, ...gameArgs],
    });
  }

  return candidates.length > 0 ? { kind: "launch", candidates } : { kind: "error", message: NO_LINUX_LAUNCHER_MESSAGE };
};

/** Backward-compatible single-choice view used by callers that only need to inspect the argv. */
export const resolveGameLaunch = (request: GameLaunchRequest): GameLaunchResolution => {
  const plan = resolveGameLaunchPlan(request);
  if (plan.kind === "error") return plan;
  const [{ command, args }] = plan.candidates;
  return { kind: "launch", command, args };
};

type LaunchProcessOptions = {
  earlyExitMs?: number;
  spawnProcess?: typeof spawn;
};

export type GameLaunchResult = { started: true; launch: GameLaunchCommand } | { started: false; message: string };

const attemptGameLaunch = (
  launch: GameLaunchCommand,
  cwd: string,
  earlyExitMs: number,
  spawnProcess: typeof spawn,
): Promise<{ started: boolean; error?: string; spawnFailed?: boolean }> =>
  new Promise((resolve) => {
    let child: ChildProcess;
    let timer: NodeJS.Timeout | undefined;
    let settled = false;
    const finish = (started: boolean, error?: string, spawnFailed?: boolean) => {
      if (settled) return;
      settled = true;
      if (timer) clearTimeout(timer);
      if (started) child.unref();
      resolve({ started, error, spawnFailed });
    };

    try {
      child = spawnProcess(launch.command, launch.args, {
        cwd,
        detached: true,
        stdio: "ignore",
        windowsHide: process.platform === "win32",
      });
    } catch (error) {
      finish(false, error instanceof Error ? error.message : String(error), true);
      return;
    }

    child.once("error", (error) => finish(false, error.message, true));
    child.once("exit", (code, signal) => {
      if (code === 0) finish(true);
      else finish(false, `exited with code ${code ?? "null"}${signal ? ` (${signal})` : ""}`);
    });
    child.once("spawn", () => {
      timer = setTimeout(() => finish(true), earlyExitMs);
    });
  });

/** The same attempt in Rust: spawn detached with ignored stdio, then the early-exit rule (`launch_io.rs`). */
const attemptGameLaunchNative = async (
  native: LaunchIoCommands,
  launch: GameLaunchCommand,
  cwd: string,
  earlyExitMs: number,
): Promise<{ started: boolean; error?: string; spawnFailed?: boolean }> => {
  const result = await native
    .launchStartProcess({ command: launch.command, args: launch.args, cwdUnits: toUtf16Units(cwd), earlyExitMs })
    .catch(rethrowNativeError);
  return result.status === "started"
    ? { started: true }
    : { started: false, error: result.error, spawnFailed: result.spawnFailed };
};

/**
 * Tries launchers in priority order, moving on only when a command cannot be started at all (a spawn throw or
 * `error` event such as ENOENT/EACCES). A launcher that started and then exited non-zero may already have handed the
 * game to Steam, so that is reported as an error and no further candidate runs.
 */
export const launchGame = async (
  candidates: GameLaunchCommand[],
  cwd: string,
  { earlyExitMs = 1500, spawnProcess }: LaunchProcessOptions = {},
): Promise<GameLaunchResult> => {
  const failures: string[] = [];
  // An injected spawn (tests) always runs the Node code; otherwise Rust starts the game when the addon is loaded.
  const native = spawnProcess ? undefined : launchIoNative.commands();
  for (const candidate of candidates) {
    const result = native
      ? await attemptGameLaunchNative(native, candidate, cwd, earlyExitMs)
      : await attemptGameLaunch(candidate, cwd, earlyExitMs, spawnProcess ?? spawn);
    if (result.started) return { started: true, launch: candidate };
    failures.push(`${candidate.launcher}: ${result.error || "failed to start"}`);
    if (!result.spawnFailed) break;
  }
  return { started: false, message: `Unable to launch the game. ${failures.join("; ")}` };
};

/** The steam_appid.txt write: Rust when the addon is loaded, else `fs.writeFileSync`. A failed write throws. */
export const writeSteamAppIdText = async (filePath: string, steamId: string): Promise<void> => {
  const native = launchIoNative.commands();
  if (!native) {
    fs.writeFileSync(filePath, steamId);
    return;
  }
  const result = await native
    .launchWriteSteamAppid({ pathUnits: toUtf16Units(filePath), text: steamId })
    .catch(rethrowNativeError);
  if (result.status === "error") throw nativeError(result.message, result.code);
};

/** Writes `steam_appid.txt` (Attila, Rome 2, Shogun 2). A failure is reported through `notify` and never thrown, so the launch continues. */
export const writeSteamAppIdFile = async (
  filePath: string,
  steamId: string,
  writeFile: (filePath: string, data: string) => void | Promise<void>,
  notify: (message: string) => void,
): Promise<boolean> => {
  try {
    await writeFile(filePath, steamId);
    return true;
  } catch (error) {
    console.error("Failed to create steam_appid.txt:", error);
    notify(`Could not write steam_appid.txt (${filePath}): ${error instanceof Error ? error.message : String(error)}`);
    return false;
  }
};

export const GAME_ALREADY_RUNNING_MESSAGE =
  "The game is already running. Close it before launching again (the headless launch with restart stops it first).";

/**
 * The startGame guard: a message when the game is running, else undefined. It trusts the running-game poll flag
 * (the one the Play buttons and the headless stop wait on) and also asks the process list, which covers the poll's
 * two-second lag. If the process list cannot be read, the flag alone decides.
 */
export const checkGameNotRunning = async (state: {
  isPolledRunning: () => boolean;
  findProcessIds: () => Promise<number[]>;
}): Promise<string | undefined> => {
  if (state.isPolledRunning()) return GAME_ALREADY_RUNNING_MESSAGE;
  try {
    if ((await state.findProcessIds()).length > 0) return GAME_ALREADY_RUNNING_MESSAGE;
  } catch (error) {
    console.error("Could not check for a running game:", error);
  }
  return undefined;
};

/** `\nadd_working_directory "<linuxBit><dir>";`, appended after the regular mod lines (`linuxBit` is "Z:" on Linux). */
export const buildExtraWorkingDirectoryLine = (directory: string, linuxBit: string) =>
  `\nadd_working_directory "${linuxBit + directory}";`;

/** `\nmod "<name>";`, appended after the regular mod lines. */
export const buildExtraModLine = (name: string) => `\nmod "${name}";`;

/** The mod list text: working-directory lines, then one `mod` line per enabled mod, joined by `\n`, then the extras. */
export const buildModListText = (workingDirectoryLines: string[], modNames: string[], extraEnabledMods: string) =>
  workingDirectoryLines.concat(modNames.map((name) => `mod "${name}";`)).join("\n") + extraEnabledMods;

/** Stages enabled modding packs in load order. Returns the first mod blocked by a newer data copy. */
export const stageLaunchModdingPacks = async (
  dataFolder: string,
  mods: ReadonlyArray<Pick<Mod, "path" | "name" | "isInModding">>,
) => {
  const sources = mods.filter((mod) => mod.isInModding);
  if (sources.length === 0) return undefined;
  const native = launchIoNative.commands();
  if (native) {
    const result = await native
      .launchStageModdingPacks({
        copies: sources.map((mod) => ({
          sourceUnits: toUtf16Units(mod.path),
          targetUnits: toUtf16Units(nodePath.join(dataFolder, mod.name)),
        })),
      })
      .catch(rethrowNativeError);
    return result.status === "targetNewer" ? sources[result.copyIndex] : undefined;
  }
  for (const mod of sources) {
    const target = nodePath.join(dataFolder, mod.name);
    const sourceStat = fs.statSync(mod.path);
    if (fs.existsSync(target) && fs.statSync(target).mtime > sourceStat.mtime) return mod;
    fs.copyFileSync(mod.path, target);
    fs.utimesSync(target, sourceStat.atime, sourceStat.mtime);
  }
  return undefined;
};

export interface LaunchModList {
  workingDirectoryLines: string[];
  modNames: string[];
  extras: ({ kind: "directory"; path: string } | { kind: "mod"; name: string })[];
}

/**
 * Writes `used_mods.txt` (utf16le without a BOM for Shogun 2, utf8 otherwise); if that fails, `my_mods.txt` as plain
 * utf8 (for every game, Shogun 2 included, as it always was). Returns the file name the game is told to read. A failure
 * of the fallback write propagates. Rust does the writing when the addon is loaded (it owns the encoding and the
 * fallback); an injected `writeFile` always runs the Node code (tests).
 */
export const writeModListFile = async (
  gamePath: string,
  list: string | LaunchModList,
  game: string,
  log: (message: string) => void = () => undefined,
  writeFile?: (filePath: string, data: string, options?: { encoding: BufferEncoding }) => void,
): Promise<"used_mods.txt" | "my_mods.txt"> => {
  const native = writeFile ? undefined : launchIoNative.commands();
  if (native) {
    log("writing used_mods.txt");
    const gamePathUnits = toUtf16Units(gamePath);
    const pending =
      typeof list === "string"
        ? native.launchWriteModList({ gamePathUnits, textUnits: toUtf16Units(list), game })
        : native.launchWriteStructuredModList({
            gamePathUnits,
            game,
            workingDirectoryLines: list.workingDirectoryLines.map(toUtf16Units),
            modNames: list.modNames.map(toUtf16Units),
            extras: list.extras.map((line) =>
              line.kind === "directory"
                ? { kind: "directory", pathUnits: toUtf16Units(line.path) }
                : { kind: "mod", nameUnits: toUtf16Units(line.name) },
            ),
          });
    const result = await pending.catch(rethrowNativeError);
    if (result.usedFallback) log("failed writing to used_mods.txt, trying to use my_mods.txt");
    return result.fileName === "my_mods.txt" ? "my_mods.txt" : "used_mods.txt";
  }
  const text =
    typeof list === "string"
      ? list
      : buildModListText(
          list.workingDirectoryLines,
          list.modNames,
          list.extras
            .map((line) =>
              line.kind === "directory" ? buildExtraWorkingDirectoryLine(line.path, "") : buildExtraModLine(line.name),
            )
            .join(""),
        );
  const write = writeFile ?? fs.writeFileSync;
  try {
    log("writing used_mods.txt");
    write(nodePath.join(gamePath, "used_mods.txt"), text, { encoding: game == "shogun2" ? "utf16le" : "utf8" });
    return "used_mods.txt";
  } catch {
    log("failed writing to used_mods.txt, trying to use my_mods.txt");
    write(nodePath.join(gamePath, "my_mods.txt"), text);
    return "my_mods.txt";
  }
};
