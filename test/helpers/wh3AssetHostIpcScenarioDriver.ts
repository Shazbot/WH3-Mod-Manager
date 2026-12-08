/**
 * Scenario driver for the WH3AssetHost IPC layer (S16-0).
 *
 * It runs one row of `test/fixtures/wh3AssetHostIpcScenarios.json` through the real `src/wh3AssetHostIpc.ts` handlers
 * (and the real `src/assetProtocol.ts`) with a fake host client and the Electron mocks of
 * `test/wh3AssetHostIpc.node.test.ts`, and returns what happened. `expect` is today's TypeScript behaviour.
 * S16-1 reads the same table from Rust (serde); S16-2 runs it through the native adapter.
 *
 * ROW FORMAT (plain JSON, byte content is never base64)
 *   name         unique, no spaces (so `-t <name>` works)
 *   description  one line, optional
 *   adapterOnly  true: not shareable, the TS test registers it as a todo (e.g. the synchronous pid kill on app exit)
 *   windowsOnly  true: depends on win32 path semantics, the TS test skips elsewhere
 *   setup        platform ("win32"), game ("wh3"), hasMainWindow (true), hostExists (true), capabilities
 *                (["exportModel.ddsTextures"]), packPaths (["C:\\packs\\a.pack"]), packPathsError, vanillaNames,
 *                userDataPreexisting [{rel, seed, size}], userDataIsFile, saveDialog {canceled?, filePath?, hold?},
 *                openDialog {canceled?, filePaths?}, readPack {files:[{name, fileSize?, seed?, size?}]},
 *                writePackError, holdProjectBuild (hold name awaited before the project pack files are built)
 *   steps        executed in order. Steps WITHOUT awaitPrev fire in the same tick as the previous step (this is how
 *                call-order cases are written). awaitPrev:true first waits until the previous work is idle.
 *                  {call, args}           an IPC handler call; its result is appended to `results`
 *                  {protocol:{url}}       a `whmm://` request through the captured protocol.handle callback;
 *                                         result {status, contentType?, cacheControl?, body?:{size,sha256}}
 *                  {advance: ms}          fake timers (setTimeout/clearTimeout only), synchronous
 *                  {release: name}        opens a hold (host reply `hold`, ensure `hold`, dialog hold, holdProjectBuild)
 *                  {decision:{requestId, skeletonName?, client?}}  the host asks the manager for a decision
 *                  {window}               "present" | "none" | "destroyed" | "throwingSend"
 *                  {game}                 changes appData.currentGame
 *                  {quit:true}            the app's before-quit listener; {exitHook:true} the process "exit" hook
 *                  {disconnect: i}        client i stops being connected
 *                  {fs:{op:"rm"|"mkdir"|"write", path, seed?, size?}}
 *                  {quiesce:true}         wait until nothing happens any more
 *                  {snapshot: name}       records the host calls made and the results settled so far (`snapshots`)
 *   hostScript   {command: [reply, ...]} replies consumed in call order across clients ("$ensureVanillaCache" scripts
 *                the vanilla cache ensure). Default replies succeed. A reply is
 *                  {error}      throw Error(message)         {never:true}  stay pending
 *                  {hold}       wait for {release}           {delayMs}     fake-timer delay first
 *                  {disconnect} the client reports not connected afterwards
 *                  {value}      raw return value
 *                  {export:{fail?, ghost?, bytes?:{seed,size}, extra?:[{rel,seed,size}], warnings?, errors?}}
 *                               exportModel/exportAnimations; the fake host writes the GLB at outputPath. `ghost`
 *                               reports success without writing the file (a later stat fails)
 *                  {batch:{count?, each?:export, overrides?:{"1":export}}}   exportModels
 *                  {painted:{generated?:[{path,seed,size}], success?, errors?, warnings?, variantMeshVirtualPath?, files?}}
 *                  {emitsDecision:{requestId, skeletonName, then:{continueWithoutSkeleton:reply, cancelExport:reply}}}
 *                  {hostFrame:{requestId, code, message}}  informational: the host frame behind the reply. The TS
 *                               client drops a frame with an empty requestId, so the reply here is the client's own
 *                               timeout; a Rust driver scripts the real frame instead
 *   expect       today's TypeScript behaviour. Only the keys present are compared. Keys: results, sends
 *                [{channel,payload,order}] (order = index in `events`), events, hostCalls [{client,command,args}],
 *                clients [{disposeCount,connected,calls}], registry {previewIds, serveTimings}, files, logs, decisions,
 *                dialogs, writes, readPackCalls, packPathRequests, snapshots
 *                A value {"$any":"string"} in an expectation matches any string (fs error texts differ between Node and Rust).
 *   expectRust   only the keys that differ for the Rust and native-adapter drivers (the 8 Rust-only paths of
 *                decisions 2 and 8, and the accepted differences of decisions 6 and 7). Never used by the TS test.
 *
 * VALUES
 *   Byte content is a seed descriptor {seed, size}: byte_i = (i*31 + seed) & 0xff. An object with exactly the numeric
 *   keys seed and size is turned into a Uint8Array in call arguments. Other descriptors in arguments:
 *   {"$undefined":true}, {"$number":"NaN"|"-0"|"1e21"|...}, {"$repeat":{"value":x,"count":n}}. Strings starting with
 *   "<tmp>" or "<userData>" are rooted in the row's temp folder; "$preview:N" is the N-th preview id seen in results.
 *   Times are fake-timer ms. Ids (random UUIDs) are normalized to <preview:N>, <batch:N>, <stage:N> in observation
 *   order; temp paths to <tmp>/...; every `timings` object to {key: typeof}.
 *
 * NOT COVERED, BY DECISION
 *   clearModelPreviewFiles has no caller in the app and is not ported: no row. The painter pack write is temp+rename in
 *   Rust (decision 7): nothing observable here unless a failure is scripted (`writePackError` covers that).
 */
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as nodePath from "node:path";
import { vi } from "vitest";

// Captured before any fake timers are installed.
const realSetTimeout = globalThis.setTimeout;
const realDelay = (ms: number) => new Promise<void>((resolve) => realSetTimeout(resolve, ms));

type Obj = Record<string, any>;

export interface ScenarioRow {
  name: string;
  description?: string;
  adapterOnly?: boolean;
  windowsOnly?: boolean;
  setup?: Obj;
  steps: Obj[];
  hostScript?: Record<string, Obj[]>;
  expect: Obj;
  expectRust?: Obj;
}

export interface ScenarioTable {
  format: string;
  rows: ScenarioRow[];
}

export const seedBytes = (seed: number, size: number) => {
  const bytes = Buffer.alloc(size);
  for (let i = 0; i < size; i += 1) bytes[i] = (i * 31 + seed) & 0xff;
  return bytes;
};

export const sha256Hex = (bytes: Uint8Array) => crypto.createHash("sha256").update(bytes).digest("hex");

const HELLO = { hostVersion: "fake", protocolVersion: 1, capabilities: [], maxFrameBytes: 1 };
const DDS_CAPABILITY = "exportModel.ddsTextures";

type Deferred = { promise: Promise<void>; resolve: () => void };

const ctrl = {
  setup: {} as Obj,
  handlers: new Map<string, (...args: any[]) => any>(),
  appListeners: new Map<string, () => void>(),
  exitListeners: [] as Array<() => void>,
  tmpRoot: "",
  userData: "",
  appPath: "",
  dataFolder: "",
  game: "wh3",
  mainWindow: null as null | Obj,
  clients: [] as FakeClient[],
  script: {} as Record<string, Obj[]>,
  capabilities: new Set<string>(),
  events: [] as string[],
  sends: [] as Obj[],
  hostCalls: [] as Obj[],
  decisions: [] as Obj[],
  dialogs: [] as Obj[],
  writes: [] as Obj[],
  readPackCalls: [] as Obj[],
  logs: [] as Obj[],
  packPathRequests: [] as unknown[],
  registry: new Set<string>(),
  holds: new Map<string, Deferred>(),
  activity: 0,
  pendingCalls: 0,
  snapshots: {} as Obj,
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response>),
};

(globalThis as Obj).__whmmScenarioControl = ctrl;

const outputRoot = () => nodePath.join(ctrl.userData, "model-previews");
const touch = (event?: string) => {
  ctrl.activity += 1;
  if (event) ctrl.events.push(event);
};

const getHold = (name: string): Deferred => {
  let hold = ctrl.holds.get(name);
  if (!hold) {
    let resolve!: () => void;
    const promise = new Promise<void>((r) => (resolve = r));
    hold = { promise, resolve };
    ctrl.holds.set(name, hold);
  }
  return hold;
};

const writeSeedFile = (target: string, seed: number, size: number) => {
  fs.mkdirSync(nodePath.dirname(target), { recursive: true });
  fs.writeFileSync(target, seedBytes(seed, size));
};

const messages = (list: unknown) => ((list as string[] | undefined) ?? []).map((message) => ({ code: "X", message }));

const buildExport = (spec: Obj, relativeOutput: string) => {
  const primary = nodePath.join(outputRoot(), ...relativeOutput.split("\\"));
  if (spec.fail) {
    return {
      success: false,
      primaryFile: null,
      auxiliaryFiles: [],
      warnings: messages(spec.warnings),
      errors: messages(spec.errors),
    };
  }
  if (!spec.ghost) {
    const bytes = spec.bytes ?? { seed: 1, size: 3 };
    writeSeedFile(primary, bytes.seed, bytes.size);
  }
  for (const extra of spec.extra ?? []) {
    writeSeedFile(nodePath.join(nodePath.dirname(primary), ...String(extra.rel).split("/")), extra.seed, extra.size);
  }
  return {
    success: true,
    primaryFile: primary,
    auxiliaryFiles: [],
    warnings: messages(spec.warnings),
    errors: messages(spec.errors),
  };
};

class FakeClient {
  readonly index: number;
  connected = false;
  disposed = false;
  disposeCount = 0;
  calls = 0;

  constructor(readonly options: Obj) {
    this.index = ctrl.clients.length;
    ctrl.clients.push(this);
  }

  get isConnected() {
    return this.connected && !this.disposed;
  }

  hasCapability(capability: string) {
    return ctrl.capabilities.has(capability);
  }

  async start() {
    await this.invoke("start", []);
    this.connected = true;
  }
  hello() {
    return this.invoke("hello", []);
  }
  initialize(request: unknown) {
    return this.invoke("initialize", [request]);
  }
  exportModel(request: unknown) {
    return this.invoke("exportModel", [request]);
  }
  exportAnimations(request: unknown) {
    return this.invoke("exportAnimations", [request]);
  }
  exportModels(request: unknown) {
    return this.invoke("exportModels", [request]);
  }
  getAnimationCatalog(assetPath: string) {
    return this.invoke("getAnimationCatalog", [assetPath]);
  }
  exportPaintedVariant(request: unknown) {
    return this.invoke("exportPaintedVariant", [request]);
  }
  shutdown() {
    return this.invoke("shutdown", []);
  }

  dispose() {
    this.disposed = true;
    this.disposeCount += 1;
    touch(`dispose:${this.index}`);
  }

  private async invoke(method: string, args: unknown[]): Promise<any> {
    this.calls += 1;
    const record: Obj = { client: this.index, command: method, args: structuredClone(args) };
    if (method === "exportPaintedVariant") {
      const request = args[0] as Obj;
      record.staged = (request.textures as Obj[]).map((texture) => {
        const bytes = fs.readFileSync(nodePath.join(outputRoot(), texture.rgbaPath));
        return { rgbaPath: texture.rgbaPath, size: bytes.length, sha256: sha256Hex(bytes) };
      });
    }
    ctrl.hostCalls.push(record);
    touch(`host:${this.index}:${method}`);
    let reply: Obj = ctrl.script[method]?.shift() ?? {};
    if (reply.hold) await getHold(reply.hold).promise;
    if (reply.delayMs) await new Promise<void>((resolve) => setTimeout(resolve, reply.delayMs));
    if (reply.never) await new Promise<void>(() => undefined);
    if (reply.emitsDecision) {
      const action = await decide(this.index, reply.emitsDecision);
      reply = { ...reply, ...(reply.emitsDecision.then?.[action] ?? {}), emitsDecision: undefined };
    }
    if (reply.disconnect) this.connected = false;
    touch();
    if (reply.error !== undefined) throw new Error(reply.error);
    if (reply.value !== undefined) return reply.value;
    switch (method) {
      case "hello":
        return HELLO;
      case "initialize":
        return {};
      case "exportModel":
      case "exportAnimations":
        return buildExport(reply.export ?? {}, (args[0] as Obj).outputPath);
      case "exportModels": {
        const request = args[0] as Obj;
        const spec = reply.batch ?? {};
        const count = spec.count ?? request.items.length;
        const exports = [];
        for (let i = 0; i < count; i += 1) {
          const item = { ...(spec.each ?? {}), ...(spec.overrides?.[String(i)] ?? {}) };
          exports.push(buildExport(item, request.items[i]?.outputPath ?? `${request.items[0].outputPath}.${i}`));
        }
        return { exports };
      }
      case "getAnimationCatalog":
        return { success: true, assetPath: args[0], hasSkeletonFile: true, animations: [], diagnostics: [] };
      case "exportPaintedVariant": {
        const request = args[0] as Obj;
        const spec = reply.painted ?? {};
        if (spec.success === false) {
          return { success: false, warnings: spec.warnings ?? [], errors: messages(spec.errors) };
        }
        const generated: Obj[] = spec.generated ?? [{ path: request.assetPath, seed: 1, size: 8 }];
        for (const file of generated) {
          writeSeedFile(
            nodePath.join(outputRoot(), request.outputDirectory, ...String(file.path).split("\\")),
            file.seed,
            file.size,
          );
        }
        return {
          success: true,
          variantMeshVirtualPath: spec.variantMeshVirtualPath ?? request.assetPath,
          files: spec.files ?? generated.map((file) => file.path),
          warnings: spec.warnings ?? [],
          errors: messages(spec.errors),
        };
      }
      default:
        return undefined;
    }
  }
}

const decide = async (clientIndex: number, spec: Obj): Promise<string> => {
  const client = ctrl.clients[clientIndex] ?? ctrl.clients[ctrl.clients.length - 1];
  const request = {
    protocolVersion: 1,
    requestId: spec.requestId,
    command: "decisionRequest" as const,
    decisionType: "missingSkeleton" as const,
    skeletonName: spec.skeletonName ?? "missing_skeleton",
  };
  const entry: Obj = { requestId: spec.requestId, action: "<pending>" };
  ctrl.decisions.push(entry);
  touch();
  const action = await client.options.onDecisionRequest(request);
  entry.action = action;
  touch();
  return action;
};

// --- Module mocks (the test files register these through vi.mock; factories run lazily) ---

const appDataStub = {
  get currentGame() {
    return ctrl.game;
  },
  set currentGame(value: string) {
    ctrl.game = value;
  },
  get allVanillaPackNames() {
    return (ctrl.setup.vanillaNames as string[] | undefined) ?? [];
  },
  get gamesToGameFolderPaths() {
    return new Proxy({}, { get: () => ({ dataFolder: ctrl.dataFolder }) });
  },
};

const pickSetup = (key: string, fallback: unknown) => (ctrl.setup[key] !== undefined ? ctrl.setup[key] : fallback);

export const scenarioMocks = {
  electron: () => ({
    ipcMain: {
      handle: (name: string, handler: (...args: any[]) => any) => ctrl.handlers.set(name, handler),
      removeHandler: (name: string) => ctrl.handlers.delete(name),
    },
    app: {
      once: (event: string, listener: () => void) => ctrl.appListeners.set(event, listener),
      getPath: () => ctrl.userData,
      getAppPath: () => ctrl.appPath,
      isPackaged: false,
    },
    dialog: {
      showSaveDialog: async (...args: unknown[]) => {
        const options = args[args.length - 1] as Obj;
        ctrl.dialogs.push({ kind: "save", withOwner: args.length === 2, options });
        touch("dialog:save");
        const configured = (ctrl.setup.saveDialog ?? {}) as Obj;
        if (configured.hold) await getHold(configured.hold).promise;
        touch();
        return {
          canceled: configured.canceled === true,
          filePath: typeof configured.filePath === "string" ? rootPath(configured.filePath) : undefined,
        };
      },
    },
    protocol: {
      handle: (_scheme: string, callback: (request: { url: string }) => Promise<Response>) => {
        ctrl.protocolHandler = callback;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
  }),
  appData: () => ({ default: appDataStub }),
  modFunctions: () => ({ getDataMod: vi.fn() }),
  supportedGames: () => ({
    gameToVanillaPacksData: { wh3: [{ name: "data.pack" }], wh2: [{ name: "data.pack" }] },
  }),
  mainWindows: () => ({
    windows: {
      get mainWindow() {
        return ctrl.mainWindow;
      },
    },
  }),
  openDialog: () => ({
    showOpenDialog: async (...args: unknown[]) => {
      ctrl.dialogs.push({ kind: "open", withOwner: args[0] !== undefined, options: args[1] });
      touch("dialog:open");
      const configured = (ctrl.setup.openDialog ?? {}) as Obj;
      return {
        canceled: configured.canceled === true,
        filePaths: ((configured.filePaths ?? []) as string[]).map((entry) => rootPath(entry)),
      };
    },
  }),
  vanillaPackFilesCache: () => ({ getVanillaPackFilesCachePath: () => "C:\\cache\\vanilla.bin" }),
  /** For tests that also use the real pack reader: only the cache path is replaced. */
  vanillaPackFilesCachePartial: (actual: Obj) => ({ ...actual, getVanillaPackFilesCachePath: () => "C:\\cache\\vanilla.bin" }),
  vanillaCache: () => ({
    ensureWh3AssetHostVanillaCache: async () => {
      touch("ensure");
      const reply: Obj = ctrl.script.$ensureVanillaCache?.shift() ?? {};
      if (reply.hold) await getHold(reply.hold).promise;
      if (reply.never) await new Promise<void>(() => undefined);
      touch();
      if (reply.error !== undefined) throw new Error(reply.error);
    },
  }),
  /** `getWh3AssetHostPackPathsForMods` is the only part of the pack-path module that is replaced. */
  packs: (actual: Obj) => ({
    ...actual,
    getWh3AssetHostPackPathsForMods: (mods: unknown) => {
      ctrl.packPathRequests.push(structuredClone(mods));
      if (ctrl.setup.packPathsError) throw new Error(ctrl.setup.packPathsError);
      return pickSetup("packPaths", ["C:\\packs\\a.pack"]);
    },
  }),
  client: (actual: Obj) => ({ ...actual, createWh3AssetHostClient: (options: Obj) => new FakeClient(options) }),
  /** The real protocol module with a log of registrations, so the registry can be observed. */
  assetProtocol: (actual: Obj) => ({
    ...actual,
    registerModelPreviewFile: (id: string, primary: string) => {
      ctrl.registry.add(id);
      touch(`register:${id}`);
      return actual.registerModelPreviewFile(id, primary);
    },
    revokeModelPreviewFile: (id: string) => {
      ctrl.registry.delete(id);
      touch(`revoke:${id}`);
      return actual.revokeModelPreviewFile(id);
    },
  }),
  packFileSerializer: () => ({
    readPack: async (path: string, options?: Obj) => {
      ctrl.readPackCalls.push({ path, options: structuredClone(options ?? {}) });
      touch();
      const files = ((ctrl.setup.readPack as Obj | undefined)?.files ?? []) as Obj[];
      const wanted = (options?.filesToRead as string[] | undefined) ?? [];
      return {
        packedFiles: files.map((file) => ({
          name: file.name,
          file_size: file.fileSize ?? file.size ?? 0,
          ...(wanted.includes(file.name) && file.size ? { buffer: seedBytes(file.seed ?? 0, file.size) } : {}),
        })),
      };
    },
    writePack: async (files: Array<{ name: string }>, packPath: string) => {
      files.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
      ctrl.writes.push({ path: packPath, files: files.map((file) => file.name) });
      touch(`write:${packPath}`);
      if (ctrl.setup.writePackError) throw new Error(ctrl.setup.writePackError);
    },
  }),
  zstd: () => ({
    compress: async (value: Uint8Array) => value,
    decompress: async (value: Uint8Array) => value,
  }),
  schema: () => ({ getSchemaForGame: vi.fn() }),
  dbRowCells: () => ({ buildRowFromValues: vi.fn() }),
  unitPainterPack: (actual: Obj) => ({
    ...actual,
    buildUnitPainterProjectPackFiles: async (...args: unknown[]) => {
      const holdName = ctrl.setup.holdProjectBuild as string | undefined;
      if (holdName) {
        touch("projectBuild");
        await getHold(holdName).promise;
      }
      return actual.buildUnitPainterProjectPackFiles(...args);
    },
  }),
};

(globalThis as Obj).__whmmScenarioMocks = scenarioMocks;

// --- Harness ---

export interface Harness {
  readonly tmpRoot: string;
  invoke: (name: string, ...args: unknown[]) => Promise<any>;
  close: () => Promise<void>;
}

const setMainWindow = (mode: string) => {
  const send = (channel: string, ...args: unknown[]) => {
    if (mode === "throwingSend") throw new Error("send failed");
    ctrl.sends.push({ channel, payload: args.length <= 1 ? args[0] : args, order: ctrl.events.length });
    touch(`send:${channel}`);
  };
  ctrl.mainWindow =
    mode === "none"
      ? null
      : { isDestroyed: () => mode === "destroyed", webContents: { send } };
};

export const openHarness = async (
  setup: Obj = {},
  hostScript: Record<string, Obj[]> = {},
  options: { fakeTimers?: boolean } = {},
): Promise<Harness> => {
  ctrl.setup = setup;
  ctrl.handlers.clear();
  ctrl.appListeners.clear();
  ctrl.exitListeners.length = 0;
  ctrl.clients.length = 0;
  ctrl.script = structuredClone(hostScript);
  ctrl.capabilities = new Set<string>((setup.capabilities as string[] | undefined) ?? [DDS_CAPABILITY]);
  for (const list of [ctrl.events, ctrl.sends, ctrl.hostCalls, ctrl.decisions, ctrl.dialogs, ctrl.writes]) list.length = 0;
  for (const list of [ctrl.readPackCalls, ctrl.logs, ctrl.packPathRequests]) list.length = 0;
  ctrl.registry.clear();
  ctrl.holds.clear();
  ctrl.activity = 0;
  ctrl.pendingCalls = 0;
  ctrl.protocolHandler = undefined;
  ctrl.snapshots = {};
  ctrl.game = (setup.game as string | undefined) ?? "wh3";

  ctrl.tmpRoot = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-wh3-ipc-scn-"));
  ctrl.userData = nodePath.join(ctrl.tmpRoot, "userData");
  ctrl.appPath = nodePath.join(ctrl.tmpRoot, "app");
  ctrl.dataFolder = nodePath.join(ctrl.tmpRoot, "data");
  if (setup.userDataIsFile) fs.writeFileSync(ctrl.userData, "not a directory");
  else fs.mkdirSync(ctrl.userData, { recursive: true });
  for (const pre of (setup.userDataPreexisting as Obj[] | undefined) ?? []) {
    writeSeedFile(nodePath.join(ctrl.userData, ...String(pre.rel).split("/")), pre.seed, pre.size);
  }
  const hostPath = nodePath.join(ctrl.tmpRoot, "WH3AssetHost.exe");
  if (setup.hostExists !== false) fs.writeFileSync(hostPath, "");
  vi.stubEnv("WH3_ASSET_HOST_PATH", setup.hostExists === false ? nodePath.join(ctrl.tmpRoot, "missing", "WH3AssetHost.exe") : hostPath);
  setMainWindow(setup.hasMainWindow === false ? "none" : "present");

  const originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");
  const originalResourcesPath = Object.getOwnPropertyDescriptor(process, "resourcesPath");
  Object.defineProperty(process, "platform", { value: (setup.platform as string | undefined) ?? "win32", configurable: true });
  Object.defineProperty(process, "resourcesPath", { value: ctrl.tmpRoot, configurable: true });
  const realOnce = process.once.bind(process);
  const onceSpy = vi.spyOn(process, "once").mockImplementation(((event: string, listener: (...args: any[]) => void) => {
    if (event === "exit") {
      ctrl.exitListeners.push(listener);
      return process;
    }
    return realOnce(event as never, listener as never);
  }) as never);
  const formatLog = (args: unknown[]) =>
    args.map((arg) => (arg instanceof Error ? `${arg.name}: ${arg.message}` : String(arg))).join(" ");
  const consoleSpies = (["log", "warn", "error"] as const).map((level) =>
    vi.spyOn(console, level).mockImplementation((...args: unknown[]) => {
      ctrl.logs.push({ level, text: formatLog(args) });
      touch();
    }),
  );
  if (options.fakeTimers !== false) vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });

  vi.resetModules();
  vi.stubEnv("WHMM_ASSET_HOST_RUNNER", "node");
  await import("../../src/wh3AssetHostIpc");
  const protocolModule = await import("../../src/assetProtocol");
  protocolModule.registerAssetProtocol({
    resolveUnitViewerAsset: async () => undefined,
    resolveVisualsDdsPreview: async () => undefined,
    resolveMapCacheImage: async () => undefined,
  });

  return {
    tmpRoot: ctrl.tmpRoot,
    invoke: (name, ...args) => {
      const handler = ctrl.handlers.get(name);
      if (!handler) throw new Error(`No IPC handler registered for '${name}'.`);
      return new Promise((resolve) => resolve(handler({}, ...args)));
    },
    close: async () => {
      vi.useRealTimers();
      for (const spy of consoleSpies) spy.mockRestore();
      onceSpy.mockRestore();
      vi.unstubAllEnvs();
      if (originalPlatform) Object.defineProperty(process, "platform", originalPlatform);
      if (originalResourcesPath) Object.defineProperty(process, "resourcesPath", originalResourcesPath);
      else delete (process as { resourcesPath?: string }).resourcesPath;
      fs.rmSync(ctrl.tmpRoot, { recursive: true, force: true });
    },
  };
};

// --- Running a row ---

const quiesce = async () => {
  let last = ctrl.activity;
  let stable = 0;
  const startedAt = Date.now();
  while (Date.now() - startedAt < 15_000) {
    await realDelay(8);
    if (ctrl.activity === last) {
      stable += 1;
      if (stable >= (ctrl.pendingCalls === 0 ? 2 : 6)) return;
    } else {
      stable = 0;
      last = ctrl.activity;
    }
  }
};

const rootPath = (value: string) => {
  const match = /^<(tmp|userData)>(.*)$/.exec(value);
  if (!match) return value;
  const root = match[1] === "tmp" ? ctrl.tmpRoot : ctrl.userData;
  const rest = match[2].replace(/^[\\/]+/, "");
  return rest ? nodePath.join(root, ...rest.split(/[\\/]/)) : root;
};

const previewIdsIn = (value: unknown, found: string[]) => {
  if (Array.isArray(value)) for (const item of value) previewIdsIn(item, found);
  else if (value && typeof value === "object") {
    for (const [key, item] of Object.entries(value)) {
      if (key === "previewId" && typeof item === "string" && !found.includes(item)) found.push(item);
      else previewIdsIn(item, found);
    }
  }
};

/** Turns the JSON descriptors of a row into runtime values (bytes, NaN, -0, repeated items, rooted paths). */
const decodeValue = (value: unknown, previews: string[]): unknown => {
  if (typeof value === "string") {
    return rootPath(value.replace(/\$preview:(\d+)/g, (token, index) => previews[Number(index) - 1] ?? token));
  }
  if (Array.isArray(value)) return value.map((item) => decodeValue(item, previews));
  if (!value || typeof value !== "object") return value;
  const keys = Object.keys(value);
  const object = value as Obj;
  if (keys.length === 2 && typeof object.seed === "number" && typeof object.size === "number") {
    return new Uint8Array(seedBytes(object.seed, object.size));
  }
  if (keys.length === 1 && keys[0] === "$undefined") return undefined;
  if (keys.length === 1 && keys[0] === "$number") return Number(object.$number);
  if (keys.length === 1 && keys[0] === "$repeat") {
    return Array.from({ length: object.$repeat.count }, () => decodeValue(object.$repeat.value, previews));
  }
  return Object.fromEntries(keys.map((key) => [key, decodeValue(object[key], previews)]));
};

const protocolResult = async (url: string) => {
  const response = await ctrl.protocolHandler!({ url });
  const bytes = new Uint8Array(await response.arrayBuffer());
  const result: Obj = { status: response.status };
  if (response.status === 200) {
    result.contentType = response.headers.get("content-type");
    result.cacheControl = response.headers.get("cache-control");
    result.body = { size: bytes.length, sha256: sha256Hex(bytes) };
  }
  return result;
};

const listFiles = (root: string) => {
  const entries: Obj[] = [];
  const walk = (directory: string) => {
    for (const name of fs.readdirSync(directory).sort()) {
      const full = nodePath.join(directory, name);
      const relative = nodePath.relative(root, full).split(nodePath.sep).join("/");
      if (fs.statSync(full).isDirectory()) {
        entries.push({ path: `${relative}/` });
        walk(full);
      } else {
        const bytes = fs.readFileSync(full);
        entries.push({ path: relative, size: bytes.length, sha256: sha256Hex(bytes) });
      }
    }
  };
  if (fs.existsSync(root) && fs.statSync(root).isDirectory()) walk(root);
  return entries;
};

const serveTimings = (actualRegistry: Set<string>, getTiming: (id: string) => Obj | undefined) => {
  const timings: Obj = {};
  for (const id of actualRegistry) {
    const timing = getTiming(id);
    if (!timing) continue;
    timings[id] = Object.fromEntries(
      Object.entries(timing).map(([key, value]) => [key, key === "requestCount" || key === "bytesRead" ? value : typeof value]),
    );
  }
  return timings;
};

export const runScenario = async (row: ScenarioRow): Promise<Obj> => {
  const harness = await openHarness(row.setup ?? {}, row.hostScript ?? {});
  try {
    const results: unknown[] = [];
    const previews: string[] = [];
    const track = (index: number, promise: Promise<unknown>) => {
      ctrl.pendingCalls += 1;
      results[index] = { $pending: true };
      promise.then(
        (value) => (results[index] = value),
        (error: unknown) => (results[index] = { $rejected: error instanceof Error ? error.message : String(error) }),
      ).finally(() => {
        ctrl.pendingCalls -= 1;
        touch();
      });
    };

    for (const step of row.steps) {
      if (step.awaitPrev || step.quiesce) await quiesce();
      previewIdsIn(results, previews);
      if (step.call) {
        const args = ((step.args ?? []) as unknown[]).map((arg) => decodeValue(arg, previews));
        track(results.length, harness.invoke(step.call, ...args));
      } else if (step.protocol) {
        track(results.length, protocolResult(decodeValue(step.protocol.url, previews) as string));
      } else if (step.advance !== undefined) {
        vi.advanceTimersByTime(step.advance);
      } else if (step.release) {
        getHold(step.release).resolve();
      } else if (step.decision) {
        void decide(step.decision.client ?? ctrl.clients.length - 1, step.decision);
      } else if (step.snapshot) {
        ctrl.snapshots[step.snapshot] = {
          hostCalls: ctrl.hostCalls.map((call) => `${call.client}:${call.command}`),
          settledResults: results.filter((entry) => !(entry as Obj)?.$pending).length,
        };
      } else if (step.window) {
        setMainWindow(step.window);
      } else if (step.game) {
        ctrl.game = step.game;
      } else if (step.quit) {
        ctrl.appListeners.get("before-quit")!();
      } else if (step.exitHook) {
        ctrl.exitListeners[0]();
      } else if (step.disconnect !== undefined) {
        ctrl.clients[step.disconnect].connected = false;
      } else if (step.fs) {
        const target = rootPath(step.fs.path);
        if (step.fs.op === "rm") fs.rmSync(target, { recursive: true, force: true });
        else if (step.fs.op === "mkdir") fs.mkdirSync(target, { recursive: true });
        else writeSeedFile(target, step.fs.seed ?? 0, step.fs.size ?? 0);
      }
    }
    await quiesce();

    const protocolModule = (await import("../../src/assetProtocol")) as Obj;
    const observation: Obj = {
      results,
      sends: ctrl.sends,
      hostCalls: ctrl.hostCalls,
      events: ctrl.events,
      clients: ctrl.clients.map((client) => ({
        disposeCount: client.disposeCount,
        connected: client.isConnected,
        calls: client.calls,
      })),
      registry: {
        previewIds: [...ctrl.registry],
        serveTimings: serveTimings(ctrl.registry, protocolModule.getModelPreviewServeTiming),
      },
      files: listFiles(ctrl.userData),
      logs: ctrl.logs,
      decisions: ctrl.decisions,
      dialogs: ctrl.dialogs,
      writes: ctrl.writes,
      readPackCalls: ctrl.readPackCalls,
      packPathRequests: ctrl.packPathRequests,
      snapshots: ctrl.snapshots,
    };
    return normalizeObservation(observation, harness.tmpRoot);
  } finally {
    await harness.close();
  }
};

// --- Normalization ---

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
const KIND_RANK: Record<string, number> = { preview: 0, batch: 1, stage: 2 };

const walkStrings = (value: unknown, visit: (text: string) => void) => {
  if (typeof value === "string") visit(value);
  else if (Array.isArray(value)) for (const item of value) walkStrings(item, visit);
  else if (value && typeof value === "object") {
    for (const [key, item] of Object.entries(value)) {
      visit(key);
      walkStrings(item, visit);
    }
  }
};

export const normalizeObservation = (observation: Obj, tmpRoot: string): Obj => {
  const kinds = new Map<string, string>();
  const order: string[] = [];
  const raise = (id: string, kind: string) => {
    const known = kinds.get(id);
    if (!known) order.push(id);
    if (!known || KIND_RANK[kind] > KIND_RANK[known]) kinds.set(id, kind);
  };
  walkStrings(observation, (text) => {
    for (const match of text.matchAll(UUID)) {
      const id = match[0];
      const before = text.slice(Math.max(0, match.index - 13), match.index);
      const after = text.slice(match.index + id.length, match.index + id.length + 38);
      if (before === "unit-painter-") raise(id, "stage");
      else if (new RegExp(`^[\\\\/]${UUID.source}`).test(after)) raise(id, "batch");
      else raise(id, "preview");
    }
  });
  const counters: Record<string, number> = {};
  const names = new Map<string, string>();
  for (const id of order) {
    const kind = kinds.get(id)!;
    counters[kind] = (counters[kind] ?? 0) + 1;
    names.set(id, `<${kind}:${counters[kind]}>`);
  }

  const text = (input: string) => {
    let output = input.replace(UUID, (id) => names.get(id) ?? id);
    output = output.split(tmpRoot).join("<tmp>");
    output = output.replace(/<tmp>[^\s"',;)\]]*/g, (token) => token.replace(/\\/g, "/"));
    // The two serve timings of a timing-report line are real durations once a protocol read happened.
    return output.includes(", protocolRequests=0,")
      ? output
      : output.replace(/protocolRead=\d+\.\d+ms/, "protocolRead=<ms>ms").replace(/protocolWindow=\d+\.\d+ms/, "protocolWindow=<ms>ms");
  };
  const walk = (value: unknown, key?: string): unknown => {
    if (typeof value === "string") return text(value);
    if (key === "timings" && value && typeof value === "object" && !Array.isArray(value)) {
      return Object.fromEntries(Object.entries(value).map(([name, item]) => [name, typeof item]));
    }
    if (value instanceof Uint8Array) return { bytes: { size: value.length, sha256: sha256Hex(value) } };
    if (Array.isArray(value)) return value.map((item) => walk(item));
    if (value && typeof value === "object") {
      return Object.fromEntries(
        Object.entries(value)
          .filter(([, item]) => item !== undefined)
          .map(([name, item]) => [text(name), walk(item, name)]),
      );
    }
    return value;
  };
  const normalized = JSON.parse(JSON.stringify(walk(observation))) as Obj;
  // Directory order depends on the random ids; sort once the ids have stable names.
  if (Array.isArray(normalized.files)) {
    normalized.files.sort((a: Obj, b: Obj) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  }
  return normalized;
};

/** Turns {"$any":"string"} placeholders of an expectation into Vitest asymmetric matchers. */
export const materializeExpected = (value: unknown, any: (type: "string") => unknown): unknown => {
  if (Array.isArray(value)) return value.map((item) => materializeExpected(item, any));
  if (value && typeof value === "object") {
    const object = value as Obj;
    if (Object.keys(object).length === 1 && object.$any === "string") return any("string");
    return Object.fromEntries(Object.entries(object).map(([key, item]) => [key, materializeExpected(item, any)]));
  }
  return value;
};
