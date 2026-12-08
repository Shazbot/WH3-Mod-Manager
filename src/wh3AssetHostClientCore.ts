// What the Node serve client (`wh3AssetHostClient.ts`) and the native one (`wh3AssetHostClientNative.ts`) share: the
// error classes, the option defaults, the request fields of each command and the reading of responses. It holds no
// Node I/O. `wh3AssetHostClient.ts` loads the native client on demand, so the native client cannot import values from
// it (a cycle); both import them from here, and `wh3AssetHostClient.ts` re-exports the public ones.
import { randomUUID } from "node:crypto";
import { WH3_ASSET_HOST_PROTOCOL_VERSION } from "./wh3AssetHostProtocol";
import type {
  Wh3AssetHostClientOptions,
  Wh3AssetHostDecisionAction,
  Wh3AssetHostDecisionRequest,
  Wh3AssetHostExportAnimationsRequest,
  Wh3AssetHostExportModelBatchRequest,
  Wh3AssetHostExportModelRequest,
  Wh3AssetHostHelloResult,
  Wh3AssetHostInitializeRequest,
  Wh3AssetHostPaintedVariantRequest,
  Wh3AssetHostResponse,
} from "./wh3AssetHostClient";

const REQUIRED_CAPABILITIES = [
  "hello",
  "initialize",
  "getAnimationCatalog",
  "exportModel",
  "exportModelBatch",
  "exportAnimations",
  "exportPaintedVariant",
  "paintedVariantRgba",
  "paintedVariantSourceOverride",
  "missingSkeletonDecision",
  "shutdown",
] as const;
export const DEFAULT_CONNECT_TIMEOUT_MS = 5000;
export const DEFAULT_CONNECT_RETRY_DELAY_MS = 50;
export const DEFAULT_REQUEST_TIMEOUT_MS = 120_000;
export const PAINTED_VARIANT_REQUEST_TIMEOUT_MS = 10 * 60_000;

export class Wh3AssetHostRemoteError extends Error {
  readonly code: string;
  readonly details?: string | null;
  readonly requestId: string;
  readonly command?: string | null;
  readonly result?: unknown;

  constructor(response: Wh3AssetHostResponse) {
    const error = response.error;
    super(error?.message ?? "WH3AssetHost request failed.");
    this.name = "Wh3AssetHostRemoteError";
    this.code = error?.code ?? "RequestFailed";
    this.details = error?.details;
    this.requestId = response.requestId;
    this.command = response.command;
    this.result = response.result;
  }
}

export class Wh3AssetHostClientError extends Error {
  readonly code: string;

  constructor(code: string, message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = "Wh3AssetHostClientError";
    this.code = code;
  }
}

export const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

export const notConnectedError = () => new Wh3AssetHostClientError("NotConnected", "WH3AssetHost is not connected.");

export const disposedError = () => new Wh3AssetHostClientError("Disposed", "WH3AssetHost client was disposed.");

export type ResolvedWh3AssetHostClientOptions = Required<
  Pick<
    Wh3AssetHostClientOptions,
    "executablePath" | "parentProcessId" | "pipeName" | "connectTimeoutMs" | "connectRetryDelayMs" | "requestTimeoutMs"
  >
>;

/** Validates the options and fills in today's defaults. */
export const resolveClientOptions = (options: Wh3AssetHostClientOptions): ResolvedWh3AssetHostClientOptions => {
  if (!options.executablePath) throw new Error("WH3AssetHost executablePath is required.");
  const parentProcessId = options.parentProcessId ?? process.pid;
  if (!Number.isInteger(parentProcessId) || parentProcessId <= 0) {
    throw new Error("WH3AssetHost parentProcessId must be a positive integer.");
  }
  return {
    executablePath: options.executablePath,
    parentProcessId,
    pipeName: options.pipeName ?? `wh3mm-asset-host-${process.pid}-${randomUUID()}`,
    connectTimeoutMs: options.connectTimeoutMs ?? DEFAULT_CONNECT_TIMEOUT_MS,
    connectRetryDelayMs: options.connectRetryDelayMs ?? DEFAULT_CONNECT_RETRY_DELAY_MS,
    requestTimeoutMs: options.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS,
  };
};

/** The value of a successful response; a `success:false` one becomes a `Wh3AssetHostRemoteError`. */
export const responseResult = (response: Wh3AssetHostResponse): unknown => {
  if (!response.success) throw new Wh3AssetHostRemoteError(response);
  return response.result;
};

/** Checks the `hello` result: protocol version, capability list and the required capabilities. */
export const validateHelloResult = (result: unknown): Wh3AssetHostHelloResult => {
  if (!isRecord(result) || result.protocolVersion !== WH3_ASSET_HOST_PROTOCOL_VERSION) {
    throw new Wh3AssetHostClientError(
      "ProtocolVersionMismatch",
      `WH3AssetHost did not report protocol version ${WH3_ASSET_HOST_PROTOCOL_VERSION}.`,
    );
  }
  const capabilities: unknown = result.capabilities;
  if (!Array.isArray(capabilities)) {
    throw new Wh3AssetHostClientError("MalformedHello", "WH3AssetHost hello response has no capability list.");
  }
  const missing = REQUIRED_CAPABILITIES.filter((capability) => !capabilities.includes(capability));
  if (missing.length > 0) {
    throw new Wh3AssetHostClientError(
      "MissingCapabilities",
      `WH3AssetHost is missing required capabilities: ${missing.join(", ")}.`,
    );
  }
  return result as unknown as Wh3AssetHostHelloResult;
};

/** The manager-facing decision request of a host `decisionRequest` frame, or null when the frame is malformed. */
export const parseDecisionRequest = (message: Record<string, unknown>): Wh3AssetHostDecisionRequest | null => {
  const { protocolVersion, requestId, decisionType, skeletonName } = message;
  if (
    protocolVersion !== WH3_ASSET_HOST_PROTOCOL_VERSION ||
    typeof requestId !== "string" ||
    !requestId ||
    decisionType !== "missingSkeleton" ||
    typeof skeletonName !== "string"
  ) {
    return null;
  }
  return {
    protocolVersion,
    requestId,
    command: "decisionRequest",
    decisionType,
    skeletonName,
    ...(typeof message.message === "string" ? { message: message.message } : {}),
  };
};

export const normalizeDecisionAction = (action: unknown): Wh3AssetHostDecisionAction =>
  action === "continueWithoutSkeleton" ? action : "cancelExport";

export const initializeFields = (request: Wh3AssetHostInitializeRequest) => ({
  packPaths: request.packPaths,
  outputRoot: request.outputRoot,
  ...(request.vanillaPackFilesCachePath ? { vanillaPackFilesCachePath: request.vanillaPackFilesCachePath } : {}),
});

export const exportModelFields = (request: Wh3AssetHostExportModelRequest) => {
  const animationPaths =
    request.animationSelections && request.animationSelections.length > 0
      ? request.animationSelections.map((selection) => selection.path)
      : (request.animationPaths ?? []);
  return {
    assetPath: request.assetPath,
    outputPath: request.outputPath,
    animationPaths,
    variantSelections: request.variantSelections ?? [],
    exportMaterials: request.exportMaterials ?? true,
    includeSkeleton: request.includeSkeleton ?? true,
    mirrorMesh: request.mirrorMesh ?? true,
    ...(request.ddsTextures ? { ddsTextures: true } : {}),
    ...(request.animationSelections && request.animationSelections.length > 0
      ? { animationSelections: request.animationSelections }
      : {}),
  };
};

export const exportAnimationsFields = (request: Wh3AssetHostExportAnimationsRequest) => ({
  assetPath: request.assetPath,
  outputPath: request.outputPath,
  animationSelections: request.animationSelections,
  variantSelections: request.variantSelections ?? [],
  mirrorMesh: request.mirrorMesh ?? true,
});

export const exportModelBatchFields = (request: Wh3AssetHostExportModelBatchRequest) => {
  const animationPaths =
    request.animationSelections && request.animationSelections.length > 0
      ? request.animationSelections.map((selection) => selection.path)
      : (request.animationPaths ?? []);
  return {
    assetPath: request.assetPath,
    items: request.items.map((item) => ({
      outputPath: item.outputPath,
      variantSelections: item.variantSelections ?? [],
    })),
    animationPaths,
    exportMaterials: request.exportMaterials ?? true,
    includeSkeleton: request.includeSkeleton ?? true,
    mirrorMesh: request.mirrorMesh ?? true,
    ...(request.ddsTextures ? { ddsTextures: true } : {}),
    ...(request.animationSelections && request.animationSelections.length > 0
      ? { animationSelections: request.animationSelections }
      : {}),
  };
};

export const paintedVariantFields = (request: Wh3AssetHostPaintedVariantRequest) => ({
  assetPath: request.assetPath,
  outputDirectory: request.outputDirectory,
  variantName: request.variantName,
  textures: request.textures.map((texture) => ({
    sourceVirtualPath: texture.sourceVirtualPath,
    rgbaPath: texture.rgbaPath,
    width: texture.width,
    height: texture.height,
  })),
  variantSelections: request.variantSelections ?? [],
});

export const paintedVariantTimeoutMs = (requestTimeoutMs: number) =>
  Math.max(requestTimeoutMs, PAINTED_VARIANT_REQUEST_TIMEOUT_MS);
