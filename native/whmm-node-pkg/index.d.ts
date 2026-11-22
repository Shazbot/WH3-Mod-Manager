export class CancelToken {
  constructor();
  cancel(): void;
  get cancelled(): boolean;
}
export function nativeVersion(): string;
export function echoBuffer(buf: Buffer): Buffer;
export function sleepTask(ms: number, token: CancelToken): Promise<boolean>;
/** Test hook: always throws a JS error from a Rust panic. */
export function panicForTest(): string;
export function decompressPackedPayloadSync(buf: Buffer, maxOutputBytes: number): Buffer;
export function decompressPackedPayloadAsync(buf: Buffer, maxOutputBytes: number): Promise<Buffer>;
/** Read-only pack handle (M2). Throws `Pack reader is closed for <path>` after `close()`. */
export class NativePackReader {
  static open(path: string, game: string, maxIndexBytes?: number): NativePackReader;
  static openAsync(path: string, game: string, maxIndexBytes?: number): Promise<NativePackReader>;
  get entryCount(): number;
  get fileSize(): number;
  /** Plain object shaped like the TypeScript `CorePack` (see src/packCore/types.ts). */
  toCorePack(): object;
  readRaw(index: number): Buffer;
  readPayload(index: number, maxLogicalPayloadBytes?: number): Promise<Buffer>;
  close(): void;
}
