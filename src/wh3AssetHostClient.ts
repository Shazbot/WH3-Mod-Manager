import { type ChildProcess, spawn } from "node:child_process";
import { createConnection } from "node:net";
import { type Duplex } from "node:stream";
import { getNativeBinding } from "./native/loader";
import {
  WH3_ASSET_HOST_PROTOCOL_VERSION,
  Wh3AssetHostFrameDecoder,
  encodeWh3AssetHostFrame,
} from "./wh3AssetHostProtocol";
import {
  Wh3AssetHostClientError,
  Wh3AssetHostRemoteError,
  disposedError,
  exportAnimationsFields,
  exportModelBatchFields,
  exportModelFields,
  initializeFields,
  isRecord,
  normalizeDecisionAction,
  notConnectedError,
  paintedVariantFields,
  paintedVariantTimeoutMs,
  parseDecisionRequest,
  resolveClientOptions,
  responseResult,
  validateHelloResult,
  type ResolvedWh3AssetHostClientOptions,
} from "./wh3AssetHostClientCore";
import type { VariantMeshSelection } from "./visuals/variantMesh";
import type { AnimationSelectionDefaults } from "./visuals/animationSelection";

/** Optional capability: the host can write block-compressed DDS textures next to the preview GLB. */
export const WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY = "exportModel.ddsTextures";
const MAX_STDERR_TAIL_CHARS = 32 * 1024;

export interface Wh3AssetHostErrorPayload {
  code: string;
  message: string;
  details?: string | null;
}

export interface Wh3AssetHostResponse<TResult = unknown> {
  protocolVersion: number;
  requestId: string;
  success: boolean;
  command?: string | null;
  result?: TResult | null;
  error?: Wh3AssetHostErrorPayload | null;
}

export interface Wh3AssetHostHelloResult {
  hostVersion: string;
  protocolVersion: number;
  capabilities: string[];
  maxFrameBytes: number;
}

export type Wh3AssetHostDecisionAction = "continueWithoutSkeleton" | "cancelExport";

export interface Wh3AssetHostDecisionRequest {
  protocolVersion: number;
  requestId: string;
  command: "decisionRequest";
  decisionType: "missingSkeleton";
  skeletonName: string;
  message?: string | null;
}

export interface Wh3AssetHostInitializeRequest {
  packPaths: string[];
  outputRoot: string;
  /** Manager-owned expanded vanilla pack index cache, if available. */
  vanillaPackFilesCachePath?: string;
}

export interface Wh3AssetHostInitializeResult {
  outputRoot: string;
  packPaths: string[];
}

export interface Wh3AssetHostExportWarning {
  code: string;
  message: string;
}

export interface Wh3AssetHostExportError {
  code: string;
  message: string;
  details?: string | null;
}

export interface Wh3AssetHostExportResult {
  success: boolean;
  primaryFile: string | null;
  auxiliaryFiles: string[];
  warnings: Wh3AssetHostExportWarning[];
  errors: Wh3AssetHostExportError[];
}

export interface Wh3AssetHostExportModelRequest {
  assetPath: string;
  outputPath: string;
  animationPaths?: string[];
  animationSelections?: readonly Wh3AssetHostAnimationReference[];
  /** Explicit choices for VMD slots; interpreted by the host when supported. */
  variantSelections?: readonly VariantMeshSelection[];
  exportMaterials?: boolean;
  includeSkeleton?: boolean;
  mirrorMesh?: boolean;
  /** Write passthrough .dds textures where possible (needs the `exportModel.ddsTextures` capability). */
  ddsTextures?: boolean;
}

export interface Wh3AssetHostExportAnimationsRequest {
  assetPath: string;
  outputPath: string;
  /** 1-200 clips. Each is written to the GLB as an animation named `clip{index}`. */
  animationSelections: readonly Wh3AssetHostAnimationReference[];
  variantSelections?: readonly VariantMeshSelection[];
  mirrorMesh?: boolean;
}

export interface Wh3AssetHostExportModelBatchItem {
  outputPath: string;
  variantSelections?: readonly VariantMeshSelection[];
}

export interface Wh3AssetHostExportModelBatchRequest {
  assetPath: string;
  items: readonly Wh3AssetHostExportModelBatchItem[];
  animationPaths?: string[];
  animationSelections?: readonly Wh3AssetHostAnimationReference[];
  exportMaterials?: boolean;
  includeSkeleton?: boolean;
  mirrorMesh?: boolean;
  /** Write passthrough .dds textures where possible (needs the `exportModel.ddsTextures` capability). */
  ddsTextures?: boolean;
}

export interface Wh3AssetHostExportModelBatchResult {
  exports: Wh3AssetHostExportResult[];
}

export interface Wh3AssetHostPaintedTextureInput {
  sourceVirtualPath: string;
  rgbaPath: string;
  width: number;
  height: number;
}

export interface Wh3AssetHostPaintedVariantRequest {
  assetPath: string;
  outputDirectory: string;
  variantName: string;
  textures: readonly Wh3AssetHostPaintedTextureInput[];
  variantSelections?: readonly VariantMeshSelection[];
}

export interface Wh3AssetHostPaintedVariantResult {
  success: boolean;
  variantMeshVirtualPath?: string | null;
  files: string[];
  warnings: string[];
  errors: Wh3AssetHostExportError[];
}

export interface Wh3AssetHostAnimationCatalog {
  success: boolean;
  assetPath: string;
  skeletonName?: string | null;
  hasSkeletonFile: boolean;
  animations: Wh3AssetHostAnimationReference[];
  /** Game animation-bin defaults, when the native host has metadata for this skeleton. */
  animationDefaults?: AnimationSelectionDefaults;
  diagnostics: string[];
}

export interface Wh3AssetHostAnimationReference {
  path: string;
  packIndex?: number | null;
  fragmentPath?: string | null;
  metadataPath?: string | null;
}

export { Wh3AssetHostClientError, Wh3AssetHostRemoteError };

type SpawnAssetHostProcess = (executablePath: string, args: readonly string[]) => ChildProcess;
type ConnectAssetHostPipe = (pipePath: string) => Promise<Duplex>;

export interface Wh3AssetHostClientOptions {
  executablePath: string;
  parentProcessId?: number;
  pipeName?: string;
  connectTimeoutMs?: number;
  connectRetryDelayMs?: number;
  requestTimeoutMs?: number;
  onDecisionRequest?: (
    request: Wh3AssetHostDecisionRequest,
  ) => Wh3AssetHostDecisionAction | Promise<Wh3AssetHostDecisionAction>;
  spawnProcess?: SpawnAssetHostProcess;
  connectPipe?: ConnectAssetHostPipe;
}

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
  timeout: NodeJS.Timeout;
}

const defaultSpawnProcess: SpawnAssetHostProcess = (executablePath, args) =>
  spawn(executablePath, [...args], {
    windowsHide: true,
    stdio: ["ignore", "ignore", "pipe"],
  });

const defaultConnectPipe: ConnectAssetHostPipe = (pipePath) =>
  new Promise((resolve, reject) => {
    const socket = createConnection(pipePath);
    const onConnect = () => {
      socket.off("error", onError);
      resolve(socket);
    };
    const onError = (error: Error) => {
      socket.off("connect", onConnect);
      socket.destroy();
      reject(error);
    };
    socket.once("connect", onConnect);
    socket.once("error", onError);
  });

const delay = (milliseconds: number) => new Promise<void>((resolve) => setTimeout(resolve, milliseconds));

const toError = (value: unknown): Error => (value instanceof Error ? value : new Error(String(value)));

export const wh3AssetHostPipePath = (pipeName: string): string => `\\\\.\\pipe\\${pipeName}`;

/** The public surface of a serve client; the Node class and the native adapter implement it. */
export interface Wh3AssetHostClientApi {
  readonly isConnected: boolean;
  start(): Promise<void>;
  hello(): Promise<Wh3AssetHostHelloResult>;
  hasCapability(capability: string): boolean;
  initialize(request: Wh3AssetHostInitializeRequest): Promise<Wh3AssetHostInitializeResult>;
  exportModel(request: Wh3AssetHostExportModelRequest): Promise<Wh3AssetHostExportResult>;
  exportAnimations(request: Wh3AssetHostExportAnimationsRequest): Promise<Wh3AssetHostExportResult>;
  exportModels(request: Wh3AssetHostExportModelBatchRequest): Promise<Wh3AssetHostExportModelBatchResult>;
  getAnimationCatalog(assetPath: string): Promise<Wh3AssetHostAnimationCatalog>;
  exportPaintedVariant(request: Wh3AssetHostPaintedVariantRequest): Promise<Wh3AssetHostPaintedVariantResult>;
  dispose(): void;
  shutdown(): Promise<void>;
}

export class Wh3AssetHostClient implements Wh3AssetHostClientApi {
  private hostCapabilities: ReadonlySet<string> = new Set();
  private readonly options: ResolvedWh3AssetHostClientOptions;
  private readonly spawnProcess: SpawnAssetHostProcess;
  private readonly connectPipe: ConnectAssetHostPipe;
  private readonly onDecisionRequest?: Wh3AssetHostClientOptions["onDecisionRequest"];
  private readonly decoder = new Wh3AssetHostFrameDecoder();
  private readonly pending = new Map<string, PendingRequest>();
  private childProcess: ChildProcess | null = null;
  private connection: Duplex | null = null;
  private nextRequestId = 1;
  private stderrTail = "";
  private processFailure: Error | null = null;
  private shuttingDown = false;

  constructor(options: Wh3AssetHostClientOptions) {
    this.options = resolveClientOptions(options);
    this.spawnProcess = options.spawnProcess ?? defaultSpawnProcess;
    this.connectPipe = options.connectPipe ?? defaultConnectPipe;
    this.onDecisionRequest = options.onDecisionRequest;
  }

  get pipeName(): string {
    return this.options.pipeName;
  }

  get pipePath(): string {
    return wh3AssetHostPipePath(this.options.pipeName);
  }

  get isConnected(): boolean {
    return this.connection !== null && !this.connection.destroyed;
  }

  get capturedStderr(): string {
    return this.stderrTail;
  }

  async start(): Promise<void> {
    if (this.isConnected) return;
    if (this.childProcess && this.childProcess.exitCode === null) this.childProcess.kill();

    this.decoder.reset();
    this.processFailure = null;
    this.stderrTail = "";
    this.shuttingDown = false;

    const args = ["serve", "--pipe", this.options.pipeName, "--parent-pid", String(this.options.parentProcessId)];
    const child = this.spawnProcess(this.options.executablePath, args);
    this.childProcess = child;
    this.bindChildProcess(child);

    const deadline = Date.now() + this.options.connectTimeoutMs;
    let lastConnectionError: Error | null = null;
    while (Date.now() <= deadline) {
      if (this.processFailure) throw this.processFailure;
      try {
        const connection = await this.connectPipe(this.pipePath);
        if (this.processFailure) {
          connection.destroy();
          throw this.processFailure;
        }
        this.connection = connection;
        this.bindConnection(connection);
        return;
      } catch (error) {
        lastConnectionError = toError(error);
        if (this.processFailure) throw this.processFailure;
        if (Date.now() >= deadline) break;
        await delay(this.options.connectRetryDelayMs);
      }
    }

    this.childProcess?.kill();
    this.childProcess = null;
    throw new Wh3AssetHostClientError(
      "ConnectionFailed",
      `Unable to connect to WH3AssetHost pipe '${this.pipePath}'.${
        lastConnectionError ? ` ${lastConnectionError.message}` : ""
      }`,
      lastConnectionError ? { cause: lastConnectionError } : undefined,
    );
  }

  async hello(): Promise<Wh3AssetHostHelloResult> {
    const result = validateHelloResult(await this.request("hello"));
    this.hostCapabilities = new Set(result.capabilities);
    return result;
  }

  /** Capabilities from the last successful hello(); empty before hello. Used for optional features. */
  hasCapability(capability: string): boolean {
    return this.hostCapabilities.has(capability);
  }

  initialize(request: Wh3AssetHostInitializeRequest): Promise<Wh3AssetHostInitializeResult> {
    return this.request<Wh3AssetHostInitializeResult>("initialize", initializeFields(request));
  }

  exportModel(request: Wh3AssetHostExportModelRequest): Promise<Wh3AssetHostExportResult> {
    return this.request<Wh3AssetHostExportResult>("exportModel", exportModelFields(request));
  }

  /** Skeleton nodes plus the requested animations only: no meshes, materials or textures. */
  exportAnimations(request: Wh3AssetHostExportAnimationsRequest): Promise<Wh3AssetHostExportResult> {
    return this.request<Wh3AssetHostExportResult>("exportAnimations", exportAnimationsFields(request));
  }

  exportModels(request: Wh3AssetHostExportModelBatchRequest): Promise<Wh3AssetHostExportModelBatchResult> {
    return this.request<Wh3AssetHostExportModelBatchResult>("exportModelBatch", exportModelBatchFields(request));
  }

  getAnimationCatalog(assetPath: string): Promise<Wh3AssetHostAnimationCatalog> {
    return this.request<Wh3AssetHostAnimationCatalog>("getAnimationCatalog", { assetPath });
  }

  exportPaintedVariant(request: Wh3AssetHostPaintedVariantRequest): Promise<Wh3AssetHostPaintedVariantResult> {
    return this.request<Wh3AssetHostPaintedVariantResult>(
      "exportPaintedVariant",
      paintedVariantFields(request),
      paintedVariantTimeoutMs(this.options.requestTimeoutMs),
    );
  }

  async shutdown(): Promise<void> {
    if (!this.isConnected) {
      this.dispose();
      return;
    }

    this.shuttingDown = true;
    try {
      await this.request("shutdown");
    } finally {
      const connection = this.connection;
      this.connection = null;
      connection?.end();
      this.rejectPending(new Wh3AssetHostClientError("Shutdown", "WH3AssetHost client shut down."));
      this.childProcess = null;
      this.decoder.reset();
      this.shuttingDown = false;
    }
  }

  dispose(): void {
    this.shuttingDown = true;
    const connection = this.connection;
    this.connection = null;
    connection?.destroy();
    const disposalError = disposedError();
    this.processFailure = disposalError;
    this.rejectPending(disposalError);

    const child = this.childProcess;
    this.childProcess = null;
    if (child && child.exitCode === null) child.kill();
    this.decoder.reset();
    this.shuttingDown = false;
  }

  private request<TResult>(
    command: string,
    fields: Record<string, unknown> = {},
    timeoutMs?: number,
  ): Promise<TResult> {
    const effectiveTimeoutMs = timeoutMs ?? this.options.requestTimeoutMs;
    const connection = this.connection;
    if (!connection || connection.destroyed) {
      return Promise.reject(notConnectedError());
    }

    const requestId = String(this.nextRequestId++);
    const frame = encodeWh3AssetHostFrame({
      protocolVersion: WH3_ASSET_HOST_PROTOCOL_VERSION,
      requestId,
      command,
      ...fields,
    });

    return new Promise<TResult>((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pending.delete(requestId);
        reject(
          new Wh3AssetHostClientError(
            "RequestTimeout",
            `WH3AssetHost '${command}' request '${requestId}' timed out after ${effectiveTimeoutMs} ms.`,
          ),
        );
      }, effectiveTimeoutMs);

      this.pending.set(requestId, {
        resolve: resolve as (value: unknown) => void,
        reject,
        timeout,
      });

      connection.write(frame, (error?: Error | null) => {
        if (!error) return;
        const pending = this.takePending(requestId);
        pending?.reject(
          new Wh3AssetHostClientError("WriteFailed", `Failed to send WH3AssetHost '${command}' request.`, {
            cause: error,
          }),
        );
      });
    });
  }

  private bindChildProcess(child: ChildProcess): void {
    child.stderr?.on("data", (chunk: Buffer | string) => {
      this.stderrTail += chunk.toString();
      if (this.stderrTail.length > MAX_STDERR_TAIL_CHARS) {
        this.stderrTail = this.stderrTail.slice(-MAX_STDERR_TAIL_CHARS);
      }
    });

    child.once("error", (error) => {
      if (this.childProcess !== child) return;
      this.processFailure = new Wh3AssetHostClientError("ProcessError", "WH3AssetHost failed to start or run.", {
        cause: error,
      });
      if (!this.shuttingDown) this.failConnection(this.processFailure);
    });

    child.once("exit", (code, signal) => {
      if (this.childProcess !== child) return;
      this.childProcess = null;
      if (this.shuttingDown) return;
      const stderr = this.stderrTail.trim();
      this.processFailure = new Wh3AssetHostClientError(
        "ProcessExited",
        `WH3AssetHost exited unexpectedly (code ${code ?? "null"}, signal ${signal ?? "none"}).${
          stderr ? `\n${stderr}` : ""
        }`,
      );
      this.failConnection(this.processFailure);
    });
  }

  private bindConnection(connection: Duplex): void {
    connection.on("data", (chunk: Buffer | string) => {
      if (this.connection !== connection) return;
      try {
        const messages = this.decoder.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk));
        for (const message of messages) this.handleResponse(message);
      } catch (error) {
        this.failConnection(error);
      }
    });

    connection.once("end", () => {
      if (this.connection !== connection) return;
      try {
        this.decoder.finish();
      } catch (error) {
        this.failConnection(error);
        return;
      }
      if (!this.shuttingDown) {
        this.failConnection(new Wh3AssetHostClientError("Disconnected", "WH3AssetHost pipe ended."));
      }
    });

    connection.once("error", (error) => {
      if (this.connection !== connection || this.shuttingDown) return;
      this.failConnection(
        new Wh3AssetHostClientError("PipeError", `WH3AssetHost pipe failed: ${error.message}`, { cause: error }),
      );
    });

    connection.once("close", () => {
      if (this.connection !== connection || this.shuttingDown) return;
      this.failConnection(new Wh3AssetHostClientError("Disconnected", "WH3AssetHost pipe closed."));
    });
  }

  private handleResponse(message: unknown): void {
    if (!isRecord(message)) {
      this.failConnection(new Wh3AssetHostClientError("MalformedResponse", "WH3AssetHost response was not an object."));
      return;
    }

    if (message.command === "decisionRequest") {
      this.handleDecisionRequest(message);
      return;
    }

    const { protocolVersion, requestId, success } = message;
    if (typeof protocolVersion !== "number" || typeof requestId !== "string" || typeof success !== "boolean") {
      this.failConnection(
        new Wh3AssetHostClientError("MalformedResponse", "WH3AssetHost response was missing envelope fields."),
      );
      return;
    }

    const pending = this.takePending(requestId);
    if (!pending) return;

    if (protocolVersion !== WH3_ASSET_HOST_PROTOCOL_VERSION) {
      pending.reject(
        new Wh3AssetHostClientError(
          "ProtocolVersionMismatch",
          `WH3AssetHost response used protocol version ${protocolVersion}; expected ${WH3_ASSET_HOST_PROTOCOL_VERSION}.`,
        ),
      );
      return;
    }

    try {
      pending.resolve(responseResult(message as unknown as Wh3AssetHostResponse));
    } catch (error) {
      pending.reject(error);
    }
  }

  private handleDecisionRequest(message: Record<string, unknown>): void {
    const request = parseDecisionRequest(message);
    if (!request) {
      this.failConnection(
        new Wh3AssetHostClientError("MalformedDecisionRequest", "WH3AssetHost decision request was malformed."),
      );
      return;
    }
    const { requestId } = request;

    Promise.resolve()
      .then(() => this.onDecisionRequest?.(request) ?? "cancelExport")
      .catch(() => "cancelExport" as const)
      .then((action) => this.sendDecisionResponse(requestId, action));
  }

  private sendDecisionResponse(requestId: string, action: unknown): void {
    const connection = this.connection;
    if (!connection || connection.destroyed) return;

    const normalizedAction = normalizeDecisionAction(action);
    const frame = encodeWh3AssetHostFrame({
      protocolVersion: WH3_ASSET_HOST_PROTOCOL_VERSION,
      requestId,
      command: "decisionResponse",
      success: true,
      action: normalizedAction,
    });

    connection.write(frame, (error?: Error | null) => {
      if (!error) return;
      this.failConnection(
        new Wh3AssetHostClientError("WriteFailed", "Failed to send WH3AssetHost decision response.", {
          cause: error,
        }),
      );
    });
  }

  private takePending(requestId: string): PendingRequest | undefined {
    const pending = this.pending.get(requestId);
    if (!pending) return undefined;
    this.pending.delete(requestId);
    clearTimeout(pending.timeout);
    return pending;
  }

  private failConnection(reason: unknown): void {
    const error = reason instanceof Error ? reason : new Error(String(reason));
    const connection = this.connection;
    this.connection = null;
    if (connection && !connection.destroyed) connection.destroy();
    this.decoder.reset();
    this.rejectPending(error);
  }

  private rejectPending(reason: Error): void {
    for (const [requestId, pending] of this.pending) {
      this.pending.delete(requestId);
      clearTimeout(pending.timeout);
      pending.reject(reason);
    }
  }
}

/**
 * The native adapter, loaded on first `start()`: `wh3AssetHostClientNative.ts` reaches the Electron main backend,
 * which this module must not import (a cycle). Until it is loaded the client is simply not connected.
 */
class LazyNativeWh3AssetHostClient implements Wh3AssetHostClientApi {
  private inner: Wh3AssetHostClientApi | null = null;
  private disposed = false;

  constructor(private readonly options: Wh3AssetHostClientOptions) {
    resolveClientOptions(options);
  }

  get isConnected(): boolean {
    return this.inner?.isConnected ?? false;
  }

  async start(): Promise<void> {
    if (this.disposed) throw disposedError();
    if (!this.inner) {
      const { Wh3AssetHostNativeClient } = await import("./wh3AssetHostClientNative");
      if (this.disposed) throw disposedError();
      this.inner = new Wh3AssetHostNativeClient(this.options);
    }
    return this.inner.start();
  }

  hello() {
    return this.inner ? this.inner.hello() : Promise.reject(notConnectedError());
  }

  hasCapability(capability: string): boolean {
    return this.inner?.hasCapability(capability) ?? false;
  }

  initialize(request: Wh3AssetHostInitializeRequest) {
    return this.inner ? this.inner.initialize(request) : Promise.reject(notConnectedError());
  }

  exportModel(request: Wh3AssetHostExportModelRequest) {
    return this.inner ? this.inner.exportModel(request) : Promise.reject(notConnectedError());
  }

  exportAnimations(request: Wh3AssetHostExportAnimationsRequest) {
    return this.inner ? this.inner.exportAnimations(request) : Promise.reject(notConnectedError());
  }

  exportModels(request: Wh3AssetHostExportModelBatchRequest) {
    return this.inner ? this.inner.exportModels(request) : Promise.reject(notConnectedError());
  }

  getAnimationCatalog(assetPath: string) {
    return this.inner ? this.inner.getAnimationCatalog(assetPath) : Promise.reject(notConnectedError());
  }

  exportPaintedVariant(request: Wh3AssetHostPaintedVariantRequest) {
    return this.inner ? this.inner.exportPaintedVariant(request) : Promise.reject(notConnectedError());
  }

  dispose(): void {
    this.disposed = true;
    this.inner?.dispose();
  }

  async shutdown(): Promise<void> {
    if (this.inner) return this.inner.shutdown();
    this.dispose();
  }
}

/**
 * The serve client the app uses. With the addon loaded and `WHMM_ASSET_HOST_RUNNER` not `node` (the S14 switch), the
 * backend supervises the host and the pipe; a Node-only override (`spawnProcess`, `connectPipe`) or the addon being
 * off gives the Node client. A native error never falls back to Node.
 */
export const createWh3AssetHostClient = (options: Wh3AssetHostClientOptions): Wh3AssetHostClientApi => {
  const nodeOnly = !!options.spawnProcess || !!options.connectPipe;
  if (!nodeOnly && process.env.WHMM_ASSET_HOST_RUNNER !== "node" && getNativeBinding()) {
    return new LazyNativeWh3AssetHostClient(options);
  }
  return new Wh3AssetHostClient(options);
};
