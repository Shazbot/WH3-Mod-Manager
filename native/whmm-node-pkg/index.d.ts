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
