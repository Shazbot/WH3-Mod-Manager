import * as fs from "node:fs/promises";
import * as path from "node:path";
import { inspect } from "node:util";
import { parseArgs } from "node:util";
import {
  createAutomationCacheService,
  createAutomationContext,
  executeAutomationRequest,
  getExitCodeForAutomationError,
  type AutomationContext,
} from "../automation/registry";
import { AutomationError, automationErrorFromUnknown } from "../automation/errors";
import { formatNativeStatus, getNativeStatus } from "../native";
import { describeBackend } from "../backend/client";
import { createHeadlessCommands } from "../backend/headless";
import { createCliProgressReporter, defaultCliCacheDirectory, formatAffectedChecklist } from "./feedback";

const rootHelp = `Usage:
  whmm pack extract [<packPath> ...] [--with-vanilla] [--language en] [--folder <path> ...] [--loose-file <path> ...] --output <directory> [--table-format tsv|raw] [--keys-first]
  whmm pack info <packPath>
  whmm pack list <packPath> [--path-prefix <path>] [--glob <pattern>]
  whmm pack read <packPath> <filePath> [--output <file>]
  whmm pack texture inspect <packPath> <filePath> [--mip <level>] [--surface <index>] [--output <preview.png>]
  whmm pack textures <packPath> [--effective] [--glob <pattern>] [--with-vanilla] [--game-data <directory>] [--input <jsonFile>]
  whmm rigid inspect <packPath> <filePath> [--texture-slots-only]
  whmm rigid patch <packPath> <filePath> --output <packPath> --input <jsonFile>
  whmm pack search <packPath> [<query>] [--regex] [--glob <pattern>] [--input <jsonFile>]
  whmm pack create <outputPath> [--input <jsonFile>]
  whmm pack write <packPath> --output <outputPath> --input <jsonFile>
  whmm pack validate <packPath> [--baseline <pack>] [--full-payloads] [--with-vanilla] [--game-data <directory>] [--input <jsonFile>]
  whmm pack clone <packPath> --output <outputPath>
  whmm pack diff <beforePath> <afterPath> [--details] [--no-moves] [--affected-units] [--with-vanilla] [--game-data <directory>] [--input <jsonFile>]
  whmm asset users <packPath> [<assetPath>] [--paths-from <file>] [--unit <key> ...] [--root-glob <pattern>] [--with-vanilla] [--input <jsonFile>]
  whmm pack subset <sourcePackPath> --include <glob> --output <outputPath> [--input <jsonFile>]
  whmm pack table read <packPath> <tablePath>
  whmm pack table query <packPath> <tablePath> --input <jsonFile>
  whmm pack table patch <packPath> <tablePath> --output <outputPath> --input <jsonFile>
  whmm asset resolve --input <jsonFile>
  whmm asset references --input <jsonFile>
  whmm asset materials --input <jsonFile>
  whmm loc lookup --input <jsonFile>
  whmm unit resolve <packPath> [<query>] [--paths-from <file>] [--search-by key|text|variant|mesh] [--match exact|contains]
  whmm unit resolve --input <jsonFile>
  whmm app status
  whmm native status
  whmm mods list [--enabled-only]
  whmm presets list
  whmm presets show --preset <name>
  whmm mods set [--preset <name>] [--only <mod> ...] [--enable <mod> ...] [--disable <mod> ...] [--order <mod> ...] [--dry-run]
  whmm game launch [--preset <name>] [--only <mod> ...] [--enable <mod> ...] [--disable <mod> ...] [--order <mod> ...] [--temporary]
    [--continue | --save <name>] [--skip-intros] [--script-logging] [--lua-socket] [--auto-start-battle | --auto-start-campaign]
    [--time-campaign-load [--campaign-load-timeout <s>]] [--game <game>] [--restart]
  whmm game relaunch [same flags as game launch]
  whmm game stop [--stop-timeout <s>]

A <packPath> may be a bare name such as my_mod.pack: it is looked up in the working directory,
then the game data folder, then the workshop folder. pack read accepts a glob such as '**/my_script.lua'
for <filePath> when it matches exactly one file.

Flags:
  --format text|json|checklist  Output format; checklist requires diff --affected-units
  --paths-from <file>  Newline-separated asset paths or unit queries (up to 1000)
  --input <file>       JSON operation fields for extract, create, write, query, patch, subset, validate, and asset tools
  --folder <path>      Recursively extract an internal folder (repeatable; default all files)
  --loose-file <path>  Include a manifest-listed loose vanilla file (repeatable)
  --table-format tsv|raw  DB/LOC extraction format (default tsv)
  --keys-first        Export table key columns first
  --language <code>   Vanilla extraction localization language (default en)
  --output <path>      Output pack, extracted file, or extraction directory
  --mip <level>        Zero-based stored DDS mip level for preview (default 0)
  --surface <index>    Zero-based DDS array/cube surface (default 0)
  --texture-slots-only Skip RMV2 geometry, UV, and parameter inspection
  --report <path>      Write the full result as a JSON report
  --include <glob>     Add a packed path glob to a subset selection (repeatable)
  --closure <mode>     Subset closure: none, direct, or transitive
  --mode <mode>        Subset mode: external or selfContained
  --strict             Reject incomplete requested closure
  --with-vanilla       Resolve against base game packs from manifest.txt
  --effective          Inventory DDS files from effective providers
  --game-data <dir>    Game data directory (otherwise WHMM_GAME_DATA_PATH, WHMM settings, or Steam discovery)
  --baseline <pack>    Compare validate diagnostics with a baseline pack
  --include-vanilla    Copy vanilla dependencies in selfContained mode
  --details            Include bounded semantic file-diff details
  --affected-units     Report unit users of changed visual files, DB rows, and LOC rows
  --unit <key>         Select an exact main-unit or land-unit key for asset users (repeatable)
  --root-glob <pattern> Filter asset-user roots by normalized full internal path (case-insensitive)
  --max-depth <0..32>  Reverse traversal depth for asset users or affected diff
  --max-nodes <number> Reverse traversal node budget
  --max-edges <number> Reverse traversal edge budget (affected diff allows up to 5000000)
  --max-roots <number> Unit visual root budget
  --max-scan-sources <number> Incoming-reference source scan budget
  --max-index-edges <number> Incoming-reference index edge budget
  --max-work-nodes <1..1000000> Asset-user total nodes across batches (default 100000)
  --max-work-edges <1..5000000> Asset-user total edges across batches (default 500000)
  --search-by <field>  Unit lookup field: key, text, variant, or mesh
  --match <mode>       Unit lookup match: exact or contains
  --glob <pattern>     Filter packed paths or texture inventory
  --file-glob <pattern> Alias for --glob on pack search
  --regex              Treat pack search queries as regular expressions
  --no-content         Search filenames without scanning file contents
  --progress           Print throttled progress to stderr (default on interactive terminals)
  --no-progress        Suppress progress output
  --no-moves           Report identical renamed files as separate additions and removals
  --semantic-offset    Semantic detail offset (default 0)
  --semantic-limit     Semantic detail page size (default 100)
  --overwrite          Atomically replace an existing output file
  --offset <number>    Result offset (default 0)
  --limit <number>     Result page size (default 100)
  --cache-dir <dir>    Managed cache root (default: platform user cache/wh3mm)
  --whmm-cache-dir <dir> Readonly GUI cache directory
  --cache-memory-mib <1..1024> Cache memory budget (default 128)
  --no-cache           Disable all automation caches
  --cache-stats        Write cache statistics to stderr
  --preset <name>      Apply a saved WHMM preset before other mod changes (presets show: the preset to describe)
  --only <mod>         Enable exactly these mods, disabling the rest (repeatable)
  --enable <mod>       Enable a mod (repeatable). Mods match pack name, Workshop ID, or display name
  --disable <mod>      Disable a mod (repeatable)
  --order <mod>        Enable and load these mods first, in the order given (repeatable); clears other manual positions
  --dry-run            Report what mods set would change without changing it
  --enabled-only       List only enabled mods
  --temporary          Launch with the given mods without saving them to WHMM's mod list
  --continue           Load the most recent save
  --save <name>        Load this save
  --skip-intros, --script-logging, --auto-start-battle, --auto-start-campaign  Turn on a launch option for this launch
  --lua-socket         Load the bundled LuaSocket DLL for this launch (wh3 only; ports 23456/23457/23458)
  --time-campaign-load Report how long a new auto-started campaign takes to load (implies --auto-start-campaign and --script-logging)
  --campaign-load-timeout <s> Seconds to wait for the load time (default 600)
  --game <game>        Refuse to launch unless WHMM is set to this game (for example wh3)
  --launch-timeout <s> Seconds to wait for the game to start (default 900)
  --restart            Stop a running game first instead of refusing (game relaunch implies it)
  --stop-timeout <s>   Seconds to wait for a stopped game to exit (default 30)
  --no-start-app       Fail instead of starting WHMM when it is not running
  --start-timeout <s>  Seconds to wait for WHMM to start and load (default 60)
  --app-path <path>    WHMM executable to start (otherwise WHMM_APP_PATH or the path WHMM records)
  --help               Show help at any command level`;

const options = {
  format: { type: "string" as const, default: "text" },
  input: { type: "string" as const },
  "paths-from": { type: "string" as const },
  output: { type: "string" as const },
  folder: { type: "string" as const, multiple: true },
  "loose-file": { type: "string" as const, multiple: true },
  "table-format": { type: "string" as const },
  "keys-first": { type: "boolean" as const },
  language: { type: "string" as const },
  mip: { type: "string" as const },
  surface: { type: "string" as const },
  "texture-slots-only": { type: "boolean" as const },
  report: { type: "string" as const },
  overwrite: { type: "boolean" as const },
  offset: { type: "string" as const },
  limit: { type: "string" as const },
  "path-prefix": { type: "string" as const },
  glob: { type: "string" as const },
  "file-glob": { type: "string" as const },
  query: { type: "string" as const },
  "case-sensitive": { type: "boolean" as const },
  regex: { type: "boolean" as const },
  "no-content": { type: "boolean" as const },
  "search-by": { type: "string" as const },
  match: { type: "string" as const },
  effective: { type: "boolean" as const },
  "affected-units": { type: "boolean" as const },
  unit: { type: "string" as const, multiple: true },
  "root-glob": { type: "string" as const },
  "max-depth": { type: "string" as const },
  "max-nodes": { type: "string" as const },
  "max-edges": { type: "string" as const },
  "max-roots": { type: "string" as const },
  "max-work-nodes": { type: "string" as const },
  "max-work-edges": { type: "string" as const },
  "max-scan-sources": { type: "string" as const },
  "max-index-edges": { type: "string" as const },
  "max-results": { type: "string" as const },
  "full-payloads": { type: "boolean" as const },
  baseline: { type: "string" as const },
  "verify-sha256": { type: "boolean" as const },
  details: { type: "boolean" as const },
  "no-moves": { type: "boolean" as const },
  "semantic-offset": { type: "string" as const },
  "semantic-limit": { type: "string" as const },
  include: { type: "string" as const, multiple: true },
  closure: { type: "string" as const },
  mode: { type: "string" as const },
  strict: { type: "boolean" as const },
  "no-strict": { type: "boolean" as const },
  "with-vanilla": { type: "boolean" as const },
  "game-data": { type: "string" as const },
  "include-vanilla": { type: "boolean" as const },
  "extract-to": { type: "string" as const },
  "pack-type": { type: "string" as const },
  "cache-dir": { type: "string" as const },
  "whmm-cache-dir": { type: "string" as const },
  "cache-memory-mib": { type: "string" as const },
  "no-cache": { type: "boolean" as const },
  "cache-stats": { type: "boolean" as const },
  progress: { type: "boolean" as const },
  "no-progress": { type: "boolean" as const },
  preset: { type: "string" as const },
  only: { type: "string" as const, multiple: true },
  enable: { type: "string" as const, multiple: true },
  disable: { type: "string" as const, multiple: true },
  order: { type: "string" as const, multiple: true },
  "dry-run": { type: "boolean" as const },
  "enabled-only": { type: "boolean" as const },
  temporary: { type: "boolean" as const },
  continue: { type: "boolean" as const },
  save: { type: "string" as const },
  "skip-intros": { type: "boolean" as const },
  "script-logging": { type: "boolean" as const },
  "lua-socket": { type: "boolean" as const },
  "time-campaign-load": { type: "boolean" as const },
  "campaign-load-timeout": { type: "string" as const },
  "auto-start-battle": { type: "boolean" as const },
  "auto-start-campaign": { type: "boolean" as const },
  game: { type: "string" as const },
  "launch-timeout": { type: "string" as const },
  restart: { type: "boolean" as const },
  "stop-timeout": { type: "string" as const },
  "no-start-app": { type: "boolean" as const },
  "start-timeout": { type: "string" as const },
  "app-path": { type: "string" as const },
  help: { type: "boolean" as const },
};

const parseCliArgs = (args: readonly string[]) => parseArgs({ args, options, allowPositionals: true, strict: true });
type CliValues = ReturnType<typeof parseCliArgs>["values"];

export interface CliIo {
  stdout(value: string): void;
  stderr(value: string): void;
}

const defaultIo: CliIo = {
  stdout: (value) => process.stdout.write(value),
  stderr: (value) => process.stderr.write(value),
};

const readInput = async (
  filePath: string | undefined,
  context: AutomationContext,
): Promise<Record<string, unknown>> => {
  if (!filePath) return {};
  const input = await context.policy.readFile(filePath);
  let parsed: unknown;
  try {
    parsed = JSON.parse(input.bytes.toString("utf8"));
  } catch (error) {
    throw new AutomationError("INVALID_ARGUMENT", `Could not parse JSON input file: ${filePath}`, error);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new AutomationError("INVALID_ARGUMENT", "JSON input must contain an object");
  }
  return parsed as Record<string, unknown>;
};

const numericOption = (value: string | undefined, flagName: string): number | undefined => {
  if (value === undefined) return undefined;
  if (!/^\d+$/.test(value))
    throw new AutomationError("INVALID_ARGUMENT", `--${flagName} must be a non-negative integer`);
  const number = Number(value);
  if (!Number.isSafeInteger(number))
    throw new AutomationError("INVALID_ARGUMENT", `--${flagName} exceeds the safe integer range`);
  return number;
};

const ensurePositionals = (command: readonly string[], min: number, max = min): void => {
  if (command.length < min || command.length > max) {
    throw new AutomationError("INVALID_ARGUMENT", `Unexpected positional arguments: ${command.join(" ")}`);
  }
};

/** `app status`, `mods list|set`, `presets list|show`, `game launch`: requests to the running WHMM app. */
const buildAppControlRequest = (
  command: readonly string[],
  values: CliValues,
  common: Record<string, unknown>,
): Record<string, unknown> => {
  ensurePositionals(command, 2);
  const [group, action] = command;
  const request: Record<string, unknown> = { ...common };
  const operation =
    group === "app" && action === "status"
      ? "app_status"
      : group === "mods" && action === "list"
        ? "mods_list"
        : group === "presets" && action === "list"
          ? "presets_list"
          : group === "presets" && action === "show"
            ? "presets_get"
            : group === "mods" && action === "set"
              ? "mods_set"
              : group === "game" && (action === "launch" || action === "relaunch")
                ? "game_launch"
                : group === "game" && action === "stop"
                  ? "game_stop"
                  : undefined;
  if (!operation) throw new AutomationError("INVALID_ARGUMENT", `Unknown command: ${command.join(" ")}`);
  const allowed: Record<string, readonly string[]> = {
    app_status: [],
    mods_list: ["enabled-only"],
    presets_list: [],
    presets_get: ["preset"],
    mods_set: ["preset", "only", "enable", "disable", "order", "dry-run"],
    game_launch: [
      "preset",
      "only",
      "enable",
      "disable",
      "order",
      "temporary",
      "continue",
      "save",
      "skip-intros",
      "script-logging",
      "lua-socket",
      "time-campaign-load",
      "campaign-load-timeout",
      "auto-start-battle",
      "auto-start-campaign",
      "game",
      "launch-timeout",
      "restart",
      "stop-timeout",
    ],
    game_stop: ["stop-timeout"],
  };
  const startFlags = ["no-start-app", "start-timeout", "app-path"];
  for (const flag of [
    ...allowed.game_launch,
    ...allowed.mods_set,
    ...allowed.mods_list,
    ...allowed.presets_get,
    ...startFlags,
  ]) {
    const isAllowed = allowed[operation].includes(flag) || (operation !== "app_status" && startFlags.includes(flag));
    if (values[flag as keyof CliValues] !== undefined && !isAllowed)
      throw new AutomationError("INVALID_ARGUMENT", `--${flag} is not used by ${group} ${action}`);
  }
  if (values.preset !== undefined) request.preset = values.preset;
  if (values.only !== undefined) request.only = values.only;
  if (values.enable !== undefined) request.enable = values.enable;
  if (values.disable !== undefined) request.disable = values.disable;
  if (values.order !== undefined) request.order = values.order;
  if (values["dry-run"] !== undefined) request.dryRun = values["dry-run"];
  if (values["enabled-only"] !== undefined) request.enabledOnly = values["enabled-only"];
  if (values.temporary !== undefined) request.temporary = values.temporary;
  if (values.continue !== undefined) request.continueLastSave = values.continue;
  if (values.save !== undefined) request.save = values.save;
  if (values.game !== undefined) request.game = values.game;
  const launchOptions: Record<string, boolean> = { ...((common.options as Record<string, boolean>) ?? {}) };
  if (values["skip-intros"]) launchOptions.skipIntroMovies = true;
  if (values["script-logging"]) launchOptions.scriptLogging = true;
  if (values["lua-socket"]) launchOptions.luaSocket = true;
  if (values["time-campaign-load"]) launchOptions.timeCampaignLoad = true;
  if (values["auto-start-battle"]) launchOptions.autoStartCustomBattle = true;
  if (values["auto-start-campaign"]) launchOptions.autoStartNewCampaign = true;
  if (Object.keys(launchOptions).length) request.options = launchOptions;
  const launchTimeout = numericOption(values["launch-timeout"], "launch-timeout");
  if (launchTimeout !== undefined) request.launchTimeoutSeconds = launchTimeout;
  const campaignLoadTimeout = numericOption(values["campaign-load-timeout"], "campaign-load-timeout");
  if (campaignLoadTimeout !== undefined) request.campaignLoadTimeoutSeconds = campaignLoadTimeout;
  if (values.restart !== undefined) request.restart = values.restart;
  if (action === "relaunch") request.restart = true;
  const stopTimeout = numericOption(values["stop-timeout"], "stop-timeout");
  if (stopTimeout !== undefined) request.stopTimeoutSeconds = stopTimeout;
  if (values["no-start-app"]) request.startApp = false;
  const startTimeout = numericOption(values["start-timeout"], "start-timeout");
  if (startTimeout !== undefined) request.startTimeoutSeconds = startTimeout;
  if (values["app-path"] !== undefined) request.appPath = values["app-path"];
  return { ...request, operation };
};

const buildRequest = async (
  command: readonly string[],
  values: CliValues,
  context: AutomationContext,
): Promise<unknown> => {
  const extra = await readInput(values.input, context);
  const common: Record<string, unknown> = { ...extra };
  const [group, action, first, second, third] = command;
  if (group === "app" || group === "mods" || group === "game" || group === "presets")
    return buildAppControlRequest(command, values, common);
  const appControlFlags = [
    "preset",
    "only",
    "enable",
    "disable",
    "order",
    "dry-run",
    "enabled-only",
    "temporary",
    "continue",
    "save",
    "skip-intros",
    "script-logging",
    "lua-socket",
    "auto-start-battle",
    "auto-start-campaign",
    "game",
    "launch-timeout",
    "restart",
    "stop-timeout",
    "no-start-app",
    "start-timeout",
    "app-path",
  ] as const;
  const misplaced = appControlFlags.filter((flag) => values[flag] !== undefined);
  if (misplaced.length)
    throw new AutomationError("INVALID_ARGUMENT", `--${misplaced[0]} requires an app, mods, presets, or game command`);
  const assetUsers = group === "asset" && action === "users";
  const affectedDiff =
    group === "pack" && action === "diff" && Boolean(values["affected-units"] || extra.affectedUnits);
  const assetUserFlags = [
    values.unit !== undefined,
    values["root-glob"] !== undefined,
    values["max-work-nodes"] !== undefined,
    values["max-work-edges"] !== undefined,
  ].some(Boolean);
  if (values.report !== undefined) common.reportPath = values.report;
  if (values.overwrite !== undefined) common.overwrite = values.overwrite;
  const offset = numericOption(values.offset, "offset");
  const limit = numericOption(values.limit, "limit");
  if (offset !== undefined) common.offset = offset;
  if (limit !== undefined) common.limit = limit;

  if (assetUserFlags && !assetUsers) {
    throw new AutomationError("INVALID_ARGUMENT", "--unit, --root-glob, and --max-work-* require asset users");
  }
  const traversalFlags = ["max-depth", "max-nodes", "max-edges", "max-roots"] as const;
  if (traversalFlags.some((flag) => values[flag] !== undefined) && !assetUsers && !affectedDiff)
    throw new AutomationError(
      "INVALID_ARGUMENT",
      "Traversal budgets require asset users or pack diff --affected-units",
    );
  const scanFlags = [
    ["max-scan-sources", "maxScanSources"],
    ["max-index-edges", "maxIndexEdges"],
  ] as const;
  if (
    scanFlags.some(([flag]) => values[flag] !== undefined) &&
    !assetUsers &&
    !affectedDiff &&
    !(group === "unit" && action === "resolve")
  )
    throw new AutomationError(
      "INVALID_ARGUMENT",
      "Incoming-reference budgets require asset users, unit resolve, or affected diff",
    );
  for (const [flag, field] of scanFlags) {
    const value = numericOption(values[flag], flag);
    if (value !== undefined)
      common[affectedDiff ? `affected${field[0].toUpperCase()}${field.slice(1)}` : field] = value;
  }
  let pathsFrom: string[] | undefined;
  if (values["paths-from"] !== undefined) {
    if (!assetUsers && !(group === "unit" && action === "resolve"))
      throw new AutomationError("INVALID_ARGUMENT", "--paths-from requires asset users or unit resolve");
    const listPath = await context.policy.assertReadPath(values["paths-from"]);
    if ((await fs.stat(listPath)).size > 1024 * 1024)
      throw new AutomationError("INVALID_ARGUMENT", "--paths-from file exceeds 1 MiB");
    const input = await context.policy.readFile(listPath);
    if (input.bytes.length > 1024 * 1024)
      throw new AutomationError("INVALID_ARGUMENT", "--paths-from file exceeds 1 MiB");
    try {
      pathsFrom = new TextDecoder("utf-8", { fatal: true })
        .decode(input.bytes)
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean);
    } catch {
      throw new AutomationError("INVALID_ARGUMENT", "--paths-from must contain UTF-8 text");
    }
    if (!pathsFrom.length || pathsFrom.length > 1000)
      throw new AutomationError("INVALID_ARGUMENT", "--paths-from must contain between 1 and 1000 nonblank lines");
    const fields = assetUsers ? ["targetPath", "targetPaths"] : ["query", "queries"];
    if (second !== undefined || fields.some((field) => extra[field] !== undefined))
      throw new AutomationError("INVALID_ARGUMENT", "Use --paths-from without a positional or JSON query/path");
  }
  if (values["with-vanilla"] !== undefined || values["game-data"] !== undefined) {
    const supportsVanilla =
      (group === "pack" && ["extract", "validate", "subset", "textures", "diff"].includes(action)) ||
      (group === "asset" && ["resolve", "references", "materials", "users"].includes(action)) ||
      (group === "loc" && action === "lookup") ||
      (group === "unit" && action === "resolve");
    if (!supportsVanilla)
      throw new AutomationError(
        "INVALID_ARGUMENT",
        "--with-vanilla and --game-data require extract, validate, subset, textures, diff, asset, loc lookup, or unit resolve",
      );
    if (values["with-vanilla"] !== undefined) common.withVanilla = values["with-vanilla"];
    if (values["game-data"] !== undefined) common.gameDataPath = values["game-data"];
  }
  if (
    [values.folder, values["loose-file"], values["table-format"], values["keys-first"], values.language].some(
      (value) => value !== undefined,
    ) &&
    !(group === "pack" && action === "extract")
  )
    throw new AutomationError(
      "INVALID_ARGUMENT",
      "--folder, --loose-file, --table-format, --keys-first, and --language require pack extract",
    );
  if (group === "rigid" && action === "inspect") {
    ensurePositionals(command, 4);
    return {
      ...common,
      operation: "rigid_inspect",
      packPath: first,
      filePath: second,
      ...(values["texture-slots-only"] ? { textureSlotsOnly: true } : {}),
    };
  }
  if (group === "rigid" && action === "patch") {
    ensurePositionals(command, 4);
    const outputPath = values.output ?? extra.outputPath;
    if (typeof outputPath !== "string")
      throw new AutomationError("INVALID_ARGUMENT", "rigid patch requires --output <packPath>");
    return { ...common, operation: "rigid_patch", packPath: first, filePath: second, outputPath };
  }
  if (group === "pack") {
    if (action === "extract") {
      const outputPath = values.output ?? extra.outputPath;
      if (typeof outputPath !== "string")
        throw new AutomationError("INVALID_ARGUMENT", "pack extract requires --output <directory>");
      return {
        ...common,
        operation: "pack_extract",
        outputPath,
        ...(command.length > 2 ? { packPaths: command.slice(2) } : {}),
        ...(values.folder === undefined ? {} : { folders: values.folder }),
        ...(values["loose-file"] === undefined ? {} : { looseFiles: values["loose-file"] }),
        ...(values["table-format"] === undefined ? {} : { tableFormat: values["table-format"] }),
        ...(values["keys-first"] === undefined ? {} : { keysFirst: values["keys-first"] }),
        ...(values.language === undefined ? {} : { language: values.language }),
      };
    }
    if (action === "textures") {
      ensurePositionals(command, 3);
      return {
        ...common,
        operation: "pack_textures",
        packPath: first,
        ...(values.glob === undefined ? {} : { glob: values.glob }),
        ...(values.effective ? { effective: true } : {}),
      };
    }
    if (action === "texture") {
      ensurePositionals(command, 5);
      if (first !== "inspect") throw new AutomationError("INVALID_ARGUMENT", `Unknown texture command: ${first}`);
      const mipLevel = numericOption(values.mip, "mip");
      const surface = numericOption(values.surface, "surface");
      return {
        ...common,
        operation: "pack_texture_inspect",
        packPath: second,
        filePath: third,
        ...(mipLevel === undefined ? {} : { mipLevel }),
        ...(surface === undefined ? {} : { surface }),
        ...(values.output === undefined ? {} : { outputPath: values.output }),
      };
    }
    if (action === "info") {
      ensurePositionals(command, 3);
      return { ...common, operation: "pack_info", packPath: first };
    }
    if (action === "list") {
      ensurePositionals(command, 3);
      if (values["path-prefix"] !== undefined) common.pathPrefix = values["path-prefix"];
      if (values.glob !== undefined) common.glob = values.glob;
      return { ...common, operation: "pack_list_files", packPath: first };
    }
    if (action === "read") {
      ensurePositionals(command, 4);
      const extractTo = values["extract-to"] ?? values.output;
      return {
        ...common,
        operation: "pack_read_file",
        packPath: first,
        filePath: second,
        ...(extractTo === undefined ? {} : { extractTo }),
      };
    }
    if (action === "search") {
      ensurePositionals(command, 3, 4);
      if (values.query !== undefined && second !== undefined)
        throw new AutomationError(
          "INVALID_ARGUMENT",
          "Provide the search query either as a positional argument or --query",
        );
      const maxResults = numericOption(values["max-results"], "max-results");
      const query = values.query ?? second ?? extra.query;
      if (values.glob !== undefined && values["file-glob"] !== undefined && values.glob !== values["file-glob"])
        throw new AutomationError("INVALID_ARGUMENT", "--glob and --file-glob must agree when both are supplied");
      const fileGlob = values.glob ?? values["file-glob"];
      return {
        ...common,
        operation: "pack_search",
        packPath: first,
        ...(query === undefined ? {} : { query }),
        ...(fileGlob === undefined ? {} : { fileGlob }),
        ...(values["case-sensitive"] === undefined ? {} : { caseSensitive: values["case-sensitive"] }),
        ...(values.regex === undefined ? {} : { regex: values.regex }),
        ...(values["no-content"] ? { content: false } : {}),
        ...(maxResults === undefined ? {} : { maxResults }),
      };
    }
    if (action === "create") {
      ensurePositionals(command, values.output || extra.outputPath ? 2 : 3);
      const outputPath = values.output ?? extra.outputPath ?? first;
      return {
        ...common,
        operation: "pack_create",
        outputPath,
        ...(values["pack-type"] === undefined ? {} : { packType: values["pack-type"] }),
      };
    }
    if (action === "write") {
      ensurePositionals(command, 3);
      return {
        ...common,
        operation: "pack_write_files",
        packPath: first,
        ...(values.output === undefined && extra.outputPath === undefined
          ? {}
          : { outputPath: values.output ?? extra.outputPath }),
      };
    }
    if (action === "validate") {
      ensurePositionals(command, 3);
      return {
        ...common,
        operation: "pack_validate",
        packPath: first,
        ...(values.baseline === undefined ? {} : { baselinePackPath: values.baseline }),
        ...(values["full-payloads"] ? { fullPayloads: true } : {}),
      };
    }
    if (action === "clone") {
      ensurePositionals(command, 3);
      return {
        ...common,
        operation: "pack_clone",
        packPath: first,
        ...(values.output === undefined && extra.outputPath === undefined
          ? {}
          : { outputPath: values.output ?? extra.outputPath }),
        ...(values["verify-sha256"] ? { verifySha256: true } : {}),
      };
    }
    if (action === "diff") {
      ensurePositionals(command, 4);
      if (values.details) common.details = true;
      if (values["no-moves"]) common.detectMoves = false;
      if (values["affected-units"]) common.affectedUnits = true;
      for (const flag of traversalFlags) {
        const value = numericOption(values[flag], flag);
        if (value !== undefined) {
          const suffix = flag
            .slice(4)
            .split("-")
            .map((part) => part[0].toUpperCase() + part.slice(1))
            .join("");
          common[`affectedMax${suffix}`] = value;
        }
      }
      if (values["path-prefix"] !== undefined) common.pathPrefix = values["path-prefix"];
      if (values.glob !== undefined) common.glob = values.glob;
      const semanticOffset = numericOption(values["semantic-offset"], "semantic-offset");
      const semanticLimit = numericOption(values["semantic-limit"], "semantic-limit");
      if (semanticOffset !== undefined) common.semanticOffset = semanticOffset;
      if (semanticLimit !== undefined) common.semanticLimit = semanticLimit;
      return { ...common, operation: "pack_diff", beforePath: first, afterPath: second };
    }
    if (action === "subset") {
      ensurePositionals(command, 3);
      if (values.strict && values["no-strict"])
        throw new AutomationError("INVALID_ARGUMENT", "Use only one of --strict or --no-strict");
      const includes =
        values.include === undefined ? [] : Array.isArray(values.include) ? values.include : [values.include];
      const globs = [
        ...(Array.isArray(extra.globs) ? extra.globs.filter((item): item is string => typeof item === "string") : []),
        ...includes,
      ];
      return {
        ...common,
        operation: "pack_subset",
        sourcePackPaths: Array.isArray(extra.sourcePackPaths) ? extra.sourcePackPaths : [first],
        ...(values.output === undefined && extra.outputPath === undefined
          ? {}
          : { outputPath: values.output ?? extra.outputPath }),
        ...(globs.length ? { globs } : {}),
        ...(values.closure === undefined ? {} : { closure: values.closure }),
        ...(values.mode === undefined ? {} : { mode: values.mode }),
        ...(values.strict ? { strict: true } : values["no-strict"] ? { strict: false } : {}),
        ...(values["include-vanilla"] ? { includeVanilla: true } : {}),
      };
    }
    if (action === "table") {
      const [, , tableAction, packPath, tablePath] = command;
      if (!["read", "query", "patch"].includes(tableAction))
        throw new AutomationError("INVALID_ARGUMENT", `Unknown table command: ${tableAction ?? "(empty)"}`);
      ensurePositionals(command, 5);
      const operation =
        tableAction === "read" ? "pack_read_table" : tableAction === "query" ? "pack_query_table" : "pack_patch_table";
      return {
        ...common,
        operation,
        packPath,
        tablePath,
        ...(values.output === undefined && extra.outputPath === undefined
          ? {}
          : { outputPath: values.output ?? extra.outputPath }),
      };
    }
  }
  if (group === "asset") {
    if (action === "users") {
      ensurePositionals(command, 3, 4);
      const request: Record<string, unknown> = {
        ...common,
        operation: "asset_users",
        packPath: first,
        ...(pathsFrom ? { targetPaths: pathsFrom } : second === undefined ? {} : { targetPath: second }),
      };
      const budgetFlags = [
        ["max-depth", "maxDepth"],
        ["max-nodes", "maxNodes"],
        ["max-edges", "maxEdges"],
        ["max-roots", "maxRoots"],
        ["max-work-nodes", "maxWorkNodes"],
        ["max-work-edges", "maxWorkEdges"],
      ] as const;
      for (const [flag, field] of budgetFlags) {
        const number = numericOption(values[flag], flag);
        if (number !== undefined) request[field] = number;
      }
      if (values.unit !== undefined) request.unitKeys = Array.isArray(values.unit) ? values.unit : [values.unit];
      if (values["root-glob"] !== undefined) request.rootGlob = values["root-glob"];
      return request;
    }
    ensurePositionals(command, 2);
    if (!values.input) throw new AutomationError("INVALID_ARGUMENT", `asset ${action} requires --input <jsonFile>`);
    if (action === "resolve") return { ...extra, ...common, operation: "asset_resolve_references" };
    if (action === "references" || action === "find-references")
      return { ...extra, ...common, operation: "asset_find_references" };
    if (action === "materials") return { ...extra, ...common, operation: "asset_materials" };
  }
  if ((group === "loc" && action === "lookup") || (group === "unit" && action === "resolve")) {
    if (group === "unit" && command.length >= 3) {
      ensurePositionals(command, 3, 4);
      if (values["search-by"] !== undefined) common.searchBy = values["search-by"];
      if (values.match !== undefined) common.match = values.match;
      const support = Array.isArray(extra.packPaths)
        ? extra.packPaths.filter((item): item is string => typeof item === "string" && item !== first)
        : [];
      return {
        ...common,
        operation: "unit_resolve",
        packPaths: [...support, first],
        ...(pathsFrom ? { queries: pathsFrom } : second === undefined ? {} : { query: second }),
      };
    }
    ensurePositionals(command, 2);
    if (!values.input) throw new AutomationError("INVALID_ARGUMENT", `${group} ${action} requires --input <jsonFile>`);
    if (group === "unit" && values["search-by"] !== undefined) common.searchBy = values["search-by"];
    if (group === "unit" && values.match !== undefined) common.match = values.match;
    if (pathsFrom) common.queries = pathsFrom;
    return { ...common, operation: group === "loc" ? "localization_lookup" : "unit_resolve" };
  }
  if (group === "table") {
    ensurePositionals(command, 4);
    if (!["read", "query", "patch"].includes(action))
      throw new AutomationError("INVALID_ARGUMENT", `Unknown table command: ${action ?? "(empty)"}`);
    const operation =
      action === "read" ? "pack_read_table" : action === "query" ? "pack_query_table" : "pack_patch_table";
    return {
      ...common,
      operation,
      packPath: first,
      tablePath: second,
      ...(values.output === undefined && extra.outputPath === undefined
        ? {}
        : { outputPath: values.output ?? extra.outputPath }),
    };
  }
  throw new AutomationError("INVALID_ARGUMENT", `Unknown command: ${command.join(" ") || "(empty)"}`);
};

const printHelp = (io: CliIo, command: readonly string[]): void => {
  io.stdout(`${rootHelp}${command.length ? `\n\nCommand: ${command.join(" ")}` : ""}\n`);
};

export const main = async (argv = process.argv.slice(2), io: CliIo = defaultIo): Promise<number> => {
  const controller = new AbortController();
  const abort = () => controller.abort();
  process.once("SIGINT", abort);
  process.once("SIGTERM", abort);
  let context: AutomationContext | undefined;
  let cacheService: ReturnType<typeof createAutomationCacheService> | undefined;
  let cacheStatsRequested = false;
  let noCache = false;
  let format: string | undefined;
  try {
    const parsed = parseCliArgs([...argv]);
    const command = parsed.positionals;
    format = parsed.values.format;
    cacheStatsRequested = Boolean(parsed.values["cache-stats"]);
    noCache = Boolean(parsed.values["no-cache"]);
    if (parsed.values.help || command.length === 0 || command.includes("help")) {
      printHelp(io, command);
      return 0;
    }
    if (command[0] === "native" && command[1] === "status" && command.length === 2) {
      const status = getNativeStatus();
      const backendLine = await describeBackend(createHeadlessCommands());
      io.stdout(
        format === "json"
          ? `${JSON.stringify({ ...status, backend: backendLine }, null, 2)}\n`
          : `${formatNativeStatus(status)}\n${backendLine}\n`,
      );
      return 0;
    }
    if (format !== "json" && format !== "text" && format !== "checklist")
      throw new AutomationError("INVALID_ARGUMENT", `Unsupported output format: ${format}`);
    if (parsed.values.progress && parsed.values["no-progress"])
      throw new AutomationError("INVALID_ARGUMENT", "Use only one of --progress and --no-progress");
    const progressEnabled =
      !parsed.values["no-progress"] && (parsed.values.progress || (io === defaultIo && process.stderr.isTTY));
    if (!noCache) {
      let memoryMiB = 128;
      if (parsed.values["cache-memory-mib"] !== undefined) {
        const value = numericOption(parsed.values["cache-memory-mib"], "cache-memory-mib");
        if (value === undefined || value < 1 || value > 1024) {
          throw new AutomationError("INVALID_ARGUMENT", "--cache-memory-mib must be between 1 and 1024");
        }
        memoryMiB = value;
      }
      cacheService = createAutomationCacheService({
        cacheDir: parsed.values["cache-dir"] ?? defaultCliCacheDirectory(),
        whmmCacheDir: parsed.values["whmm-cache-dir"],
        memoryMiB,
        onWarning: (message) => io.stderr(`[info] ${message}\n`),
      });
    }
    context = createAutomationContext({
      signal: controller.signal,
      ...(progressEnabled ? { progress: createCliProgressReporter(io.stderr) } : {}),
      ...(cacheService ? { cache: cacheService } : {}),
    });
    if (cacheService) {
      try {
        await cacheService.validateConfiguredPaths(context.policy);
      } catch (error) {
        if (parsed.values["cache-dir"] !== undefined || automationErrorFromUnknown(error).code !== "IO_ACCESS")
          throw error;
        await cacheService.close();
        io.stderr("[info] Default disk cache unavailable; using memory cache.\n");
        cacheService = createAutomationCacheService({
          whmmCacheDir: parsed.values["whmm-cache-dir"],
          memoryMiB: numericOption(parsed.values["cache-memory-mib"], "cache-memory-mib") ?? 128,
          onWarning: (message) => io.stderr(`[info] ${message}\n`),
        });
        context.cache = cacheService;
        await cacheService.validateConfiguredPaths(context.policy);
      }
    }
    const request = await buildRequest(command, parsed.values, context);
    if (format === "checklist") {
      const value = request as Record<string, unknown>;
      if (value.operation !== "pack_diff" || !value.affectedUnits)
        throw new AutomationError("INVALID_ARGUMENT", "--format checklist requires pack diff --affected-units");
    }
    for (const inputSource of [parsed.values.input, parsed.values["paths-from"]].filter(
      (value): value is string => value !== undefined,
    )) {
      const inputPath = await context.policy.assertReadPath(inputSource);
      if (request && typeof request === "object") {
        const candidate = request as Record<string, unknown>;
        if (candidate.operation === "pack_extract" && typeof candidate.outputPath === "string") {
          const root = await context.policy.assertWritePath(candidate.outputPath);
          const relative = path.relative(root, inputPath);
          if (
            relative === "" ||
            (!path.isAbsolute(relative) && relative !== ".." && !relative.startsWith(`..${path.sep}`))
          )
            throw new AutomationError("CONFLICT", "Extraction directory must not contain the CLI input file");
        }
        const outputs = [
          candidate.outputPath,
          candidate.extractTo,
          candidate.reportPath,
          candidate.manifestPath,
        ].filter((value): value is string => typeof value === "string");
        for (const outputPath of outputs) await context.policy.assertOutputDistinctFromSources(outputPath, [inputPath]);
      }
    }
    const response = await executeAutomationRequest(request, context);
    if (!response.ok) {
      io.stdout(`${JSON.stringify(response)}\n`);
      io.stderr(`${response.error.code}: ${response.error.message}\n`);
      return getExitCodeForAutomationError(response.error.code);
    }
    for (const item of response.diagnostics) {
      io.stderr(`[${item.severity}] ${item.code}: ${item.message}${item.path ? ` (${item.path})` : ""}\n`);
    }
    if (format === "json") io.stdout(`${JSON.stringify(response)}\n`);
    else if (format === "checklist") io.stdout(formatAffectedChecklist(response.data as Record<string, unknown>));
    else
      io.stdout(
        `${inspect(response.data, { colors: io === defaultIo && process.stdout.isTTY, depth: null, compact: false })}\n`,
      );
    if (
      request &&
      typeof request === "object" &&
      (request as Record<string, unknown>).operation === "pack_validate" &&
      (response.data as { valid?: boolean }).valid === false
    )
      return 5;
    return 0;
  } catch (error) {
    const normalized = automationErrorFromUnknown(error);
    const failure = {
      ok: false,
      error: {
        code: normalized.code,
        message: normalized.message,
        ...(normalized.details === undefined ? {} : { details: normalized.details }),
      },
    };
    io.stdout(`${JSON.stringify(failure)}\n`);
    io.stderr(`${normalized.code}: ${normalized.message}\n`);
    return getExitCodeForAutomationError(normalized.code);
  } finally {
    if (cacheStatsRequested) {
      const snapshot = cacheService?.stats() ?? {
        enabled: false,
        memoryLimitBytes: 0,
        retainedBytes: 0,
        readerCount: 0,
        maxReaders: 0,
        entries: { packIndexes: 0, typedTables: 0, dbReaders: 0, locReaders: 0 },
        hits: { packIndexes: 0, typedTables: 0, dbReaders: 0, locReaders: 0 },
        misses: { packIndexes: 0, typedTables: 0, dbReaders: 0, locReaders: 0 },
        sourceFallbacks: 0,
        persistentWrites: 0,
      };
      io.stderr(`[cache-stats] ${JSON.stringify(snapshot)}\n`);
    }
    await cacheService?.close();
    process.off("SIGINT", abort);
    process.off("SIGTERM", abort);
  }
};

if (require.main === module) {
  void main().then((exitCode) => {
    process.exitCode = exitCode;
  });
}
