import { toBackendCommandError, type Commands } from "./backend/client";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import { getNativeBinding } from "./native/loader";
import type {
  Wh3AssetHostAnimationCatalog,
  Wh3AssetHostClientApi,
  Wh3AssetHostClientOptions,
  Wh3AssetHostExportAnimationsRequest,
  Wh3AssetHostExportModelBatchRequest,
  Wh3AssetHostExportModelBatchResult,
  Wh3AssetHostExportModelRequest,
  Wh3AssetHostExportResult,
  Wh3AssetHostHelloResult,
  Wh3AssetHostInitializeRequest,
  Wh3AssetHostInitializeResult,
  Wh3AssetHostPaintedVariantRequest,
  Wh3AssetHostPaintedVariantResult,
  Wh3AssetHostResponse,
} from "./wh3AssetHostClient";
import {
  Wh3AssetHostClientError,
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
import { Wh3AssetHostProtocolError, type Wh3AssetHostProtocolErrorCode } from "./wh3AssetHostProtocol";

/**
 * The serve client on the backend's `asset_host_serve_*` commands (S15): Rust spawns the host, owns the pipe, frames,
 * correlates and times out the requests; this class keeps the `Wh3AssetHostClient` surface, rebuilds its errors and
 * answers decision requests. `wh3AssetHostClient.ts` loads this module on demand (it reaches the Electron main
 * backend), through `createWh3AssetHostClient`.
 */

/** What the adapter needs from the backend; tests replace `wh3AssetHostClientNative.commands`. */
export type Wh3AssetHostClientNativeCommands = Pick<
  Commands,
  "assetHostServeStart" | "assetHostServeRequest" | "assetHostServeDecide"
> & {
  subscribe: typeof subscribeBackendEvents;
  cancel: (requestId: string) => void;
  /** Kills the host process by pid, ignoring errors; `dispose` does it before the cancel (see `dispose`). */
  killProcess: (pid: number) => void;
};

export const wh3AssetHostClientNative: { commands: () => Wh3AssetHostClientNativeCommands | undefined } = {
  commands: () => {
    if (!getNativeBinding()) return undefined;
    const commands = createMainCommands();
    return {
      assetHostServeStart: commands.assetHostServeStart,
      assetHostServeRequest: commands.assetHostServeRequest,
      assetHostServeDecide: commands.assetHostServeDecide,
      subscribe: subscribeBackendEvents,
      cancel: (requestId) => getMainBackend().cancel(requestId),
      killProcess: (pid) => {
        try {
          process.kill(pid);
        } catch {
          // The host may already be gone.
        }
      },
    };
  },
};

const FRAMING_CODES: ReadonlySet<string> = new Set([
  "EmptyFrame",
  "FrameTooLarge",
  "TruncatedFrame",
  "InvalidUtf8",
  "MalformedJson",
]);

const toUnits = (text: string) => Array.from({ length: text.length }, (_, index) => text.charCodeAt(index));

let sessionSequence = 0;

interface Session {
  readonly id: string;
  pid: number | null;
  connected: boolean;
  disposed: boolean;
  /** The start command has settled. */
  ended: boolean;
  /** Settles (never rejects) when the start command has. */
  endedPromise: Promise<void>;
  unsubscribe: () => void;
  readonly pending: Set<(error: Error) => void>;
}

/** How long `shutdown` waits for the host to exit after its reply; the Node client does not wait at all. */
const SHUTDOWN_END_TIMEOUT_MS = 5000;

export class Wh3AssetHostNativeClient implements Wh3AssetHostClientApi {
  private readonly options: ResolvedWh3AssetHostClientOptions;
  private readonly onDecisionRequest?: Wh3AssetHostClientOptions["onDecisionRequest"];
  private readonly commands: Wh3AssetHostClientNativeCommands;
  private hostCapabilities: ReadonlySet<string> = new Set();
  private session: Session | null = null;

  constructor(options: Wh3AssetHostClientOptions) {
    this.options = resolveClientOptions(options);
    this.onDecisionRequest = options.onDecisionRequest;
    const commands = wh3AssetHostClientNative.commands();
    if (!commands) throw new Error("The native backend is not available");
    this.commands = commands;
  }

  get isConnected(): boolean {
    return !!this.session?.connected;
  }

  async start(): Promise<void> {
    if (this.isConnected) return;
    if (this.session) this.dispose();
    this.hostCapabilities = new Set();

    const commands = this.commands;
    const options = this.options;
    const id = `asset-host-serve-${(sessionSequence += 1)}`;
    let resolveEnded!: () => void;
    const session: Session = {
      id,
      pid: null,
      connected: false,
      disposed: false,
      ended: false,
      endedPromise: new Promise<void>((resolve) => (resolveEnded = resolve)),
      unsubscribe: () => undefined,
      pending: new Set(),
    };
    this.session = session;

    return new Promise<void>((resolve, reject) => {
      session.unsubscribe = commands.subscribe((name, payloadJson) => {
        if (name !== "asset_host_serve_connected" && name !== "asset_host_serve_decision") return;
        const payload = JSON.parse(payloadJson) as { requestId: string; pid?: number; decisionJson?: string };
        if (payload.requestId !== id || session.disposed || session.ended) return;
        if (name === "asset_host_serve_connected") {
          session.pid = payload.pid ?? null;
          session.connected = true;
          resolve();
        } else {
          this.handleDecision(session, payload.decisionJson ?? "");
        }
      });
      const settled = () => {
        session.connected = false;
        session.ended = true;
        session.unsubscribe();
        resolveEnded();
      };
      commands
        .assetHostServeStart(
          {
            executableUnits: toUnits(options.executablePath),
            pipeName: options.pipeName,
            parentPid: options.parentProcessId,
            connectTimeoutMs: options.connectTimeoutMs,
            connectRetryDelayMs: options.connectRetryDelayMs,
          },
          id,
        )
        .then(
          () => {
            settled();
            reject(new Wh3AssetHostClientError("Disconnected", "WH3AssetHost session ended before it connected."));
          },
          (error: unknown) => {
            settled();
            reject(this.rebuildError(session, error));
          },
        );
    });
  }

  async hello(): Promise<Wh3AssetHostHelloResult> {
    const result = validateHelloResult(await this.request("hello", {}));
    this.hostCapabilities = new Set(result.capabilities);
    return result;
  }

  hasCapability(capability: string): boolean {
    return this.hostCapabilities.has(capability);
  }

  initialize(request: Wh3AssetHostInitializeRequest): Promise<Wh3AssetHostInitializeResult> {
    return this.request<Wh3AssetHostInitializeResult>("initialize", initializeFields(request));
  }

  exportModel(request: Wh3AssetHostExportModelRequest): Promise<Wh3AssetHostExportResult> {
    return this.request<Wh3AssetHostExportResult>("exportModel", exportModelFields(request));
  }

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

  /** Requests `shutdown`, then waits for the session (the host's exit) to end. */
  async shutdown(): Promise<void> {
    const session = this.session;
    if (!session?.connected) {
      this.dispose();
      return;
    }
    try {
      await this.request("shutdown", {});
    } finally {
      session.connected = false;
    }
    let timer: NodeJS.Timeout | undefined;
    await Promise.race([
      session.endedPromise,
      new Promise((resolve) => (timer = setTimeout(resolve, SHUTDOWN_END_TIMEOUT_MS))),
    ]);
    clearTimeout(timer);
    if (!session.ended) {
      // The host never exited after its shutdown reply: kill it (dispose skips the kill once not connected) and cancel.
      if (session.pid !== null && !session.disposed) this.commands.killProcess(session.pid);
      this.dispose();
    }
  }

  /**
   * Synchronous, in this order: not connected, pending requests rejected with `Disposed`, the host process killed (an
   * app-exit handler cannot wait for an async cancel), the session cancelled in the backend. The backend treats the
   * kill as an ordinary exit while it is cancelling.
   */
  dispose(): void {
    const session = this.session;
    if (!session || session.disposed) return;
    session.disposed = true;
    const wasConnected = session.connected;
    session.connected = false;
    const error = disposedError();
    for (const reject of [...session.pending]) reject(error);
    session.pending.clear();
    if (wasConnected && session.pid !== null) this.commands.killProcess(session.pid);
    this.commands.cancel(session.id);
    session.unsubscribe();
    void this.cancelUntilEnded(session);
  }

  /** A cancel that arrives before the backend registered the start command is ignored, so repeat it. */
  private async cancelUntilEnded(session: Session): Promise<void> {
    for (let attempt = 0; attempt < 80 && !session.ended; attempt += 1) {
      let timer: NodeJS.Timeout | undefined;
      await Promise.race([session.endedPromise, new Promise((resolve) => (timer = setTimeout(resolve, 25)))]);
      clearTimeout(timer);
      if (!session.ended) this.commands.cancel(session.id);
    }
  }

  private request<TResult>(command: string, fields: Record<string, unknown>, timeoutMs?: number): Promise<TResult> {
    const session = this.session;
    if (!session?.connected) return Promise.reject(notConnectedError());
    return new Promise<TResult>((resolve, reject) => {
      const fail = (error: Error) => {
        session.pending.delete(fail);
        reject(error);
      };
      session.pending.add(fail);
      this.commands
        .assetHostServeRequest({
          sessionId: session.id,
          command,
          fieldsJson: JSON.stringify(fields),
          timeoutMs: timeoutMs ?? this.options.requestTimeoutMs,
        })
        .then(
          ({ responseJson }) => {
            if (!session.pending.delete(fail)) return;
            try {
              resolve(responseResult(JSON.parse(responseJson) as Wh3AssetHostResponse) as TResult);
            } catch (error) {
              reject(error);
            }
          },
          (error: unknown) => {
            if (!session.pending.delete(fail)) return;
            reject(this.rebuildError(session, error));
          },
        );
    });
  }

  private handleDecision(session: Session, decisionJson: string): void {
    let message: unknown;
    try {
      message = JSON.parse(decisionJson);
    } catch {
      return;
    }
    const request = isRecord(message) ? parseDecisionRequest(message) : null;
    if (!request) return;
    Promise.resolve()
      .then(() => this.onDecisionRequest?.(request) ?? "cancelExport")
      .catch(() => "cancelExport" as const)
      .then((action) => {
        if (!session.connected) return;
        return this.commands
          .assetHostServeDecide({
            sessionId: session.id,
            decisionRequestId: request.requestId,
            action: normalizeDecisionAction(action),
          })
          .catch(() => undefined);
      });
  }

  /** The Node client's error classes from a backend command error; the message is Rust's, unchanged. */
  private rebuildError(session: Session, error: unknown): Error {
    const failure = toBackendCommandError(error);
    if (failure.code === "CANCELLED" && session.disposed) return disposedError();
    if (FRAMING_CODES.has(failure.code)) {
      return new Wh3AssetHostProtocolError(failure.code as Wh3AssetHostProtocolErrorCode, failure.message);
    }
    return new Wh3AssetHostClientError(failure.code, failure.message);
  }
}
