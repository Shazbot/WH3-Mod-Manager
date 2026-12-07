import * as fs from "fs";

import { subscribeBackendEvents } from "./backend/main";
import { gameLogsNative, toUtf16Units } from "./utility/gameLogsNative";
import { cancelUntilSettled } from "./utility/watchNative";
import type { GameLogsNativeCommands } from "./utility/gameLogsNative";

/** Decodes as UTF-8, falling back to latin1 when the bytes are not valid UTF-8. */
export const decodeLogBytes = (buffer: Buffer): string => {
  try {
    return new TextDecoder("utf-8", { fatal: true }).decode(buffer).replace(/^﻿/, "");
  } catch {
    return buffer.toString("latin1");
  }
};

const splitLines = (text: string) => text.split(/\r?\n/);

let tailSequence = 0;

export type GameLogTailOptions = {
  onAppend: (lines: string[]) => void;
  /** Called after truncation with the file's full contents, instead of onAppend. */
  onReset?: (lines: string[]) => void;
  intervalMs?: number;
};

/**
 * Follows one growing log file. The game holds the file open on Windows, so fs events are
 * unreliable and the size is polled instead. Only complete lines are emitted; a trailing partial
 * line is left unread (the offset stops at the last newline) until its newline arrives.
 */
export class GameLogTail {
  private offset = 0;
  private timer: NodeJS.Timeout | undefined;
  private isReading = false;
  private isClosed = false;
  private readonly nativeCommands: GameLogsNativeCommands | undefined = gameLogsNative.commands();
  private nativeRequest: { requestId: string; task: Promise<unknown>; unsubscribe: () => void } | undefined;

  constructor(
    private readonly filePath: string,
    private readonly options: GameLogTailOptions,
  ) {}

  /** Reads the whole file and returns its complete lines, then starts following it. */
  async open(): Promise<string[]> {
    if (this.nativeCommands?.gameLogTailStart) return this.openNative(this.nativeCommands.gameLogTailStart);
    const lines = await this.readFrom(0);
    if (!this.isClosed) this.timer = setInterval(() => void this.poll(), this.options.intervalMs ?? 250);
    return lines;
  }

  /** Stops following. With the Rust tail the returned promise ends once its command has. */
  close(): Promise<void> {
    this.isClosed = true;
    if (this.timer) clearInterval(this.timer);
    this.timer = undefined;
    const request = this.nativeRequest;
    this.nativeRequest = undefined;
    if (!request) return Promise.resolve();
    request.unsubscribe();
    return cancelUntilSettled([request.requestId], request.task);
  }

  /**
   * The Rust command reads the whole file, sends it as its first event, then polls the size and sends whole lines.
   * A failed first read rejects the command, and so this.
   */
  private openNative(start: NonNullable<GameLogsNativeCommands["gameLogTailStart"]>): Promise<string[]> {
    const requestId = `game-log-tail-${(tailSequence += 1)}`;
    return new Promise<string[]>((resolve, reject) => {
      let isFirst = true;
      const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
        if (name !== "game_log_tail" || this.isClosed) return;
        const payload = JSON.parse(payloadJson) as { requestId: string; lines: string[]; isReset: boolean };
        if (payload.requestId !== requestId) return;
        if (isFirst) {
          isFirst = false;
          resolve(payload.lines);
        } else if (payload.isReset) {
          (this.options.onReset ?? this.options.onAppend)(payload.lines);
        } else {
          this.options.onAppend(payload.lines);
        }
      });
      const task = start(
        { pathUnits: toUtf16Units(this.filePath), intervalMs: this.options.intervalMs ?? 250 },
        requestId,
      ).then(
        () => undefined,
        (error: unknown) => {
          if (isFirst) {
            isFirst = false;
            reject(error);
          }
        },
      );
      this.nativeRequest = { requestId, task, unsubscribe };
    });
  }

  private async readFrom(start: number): Promise<string[]> {
    this.offset = start;
    return this.readNew();
  }

  private async readNew(): Promise<string[]> {
    if (this.nativeCommands) {
      const result = await this.nativeCommands.gameLogReadTail({
        pathUnits: toUtf16Units(this.filePath),
        offset: this.offset,
      });
      if (typeof result.offset !== "number" || !Number.isSafeInteger(result.offset) || result.offset < this.offset)
        throw new Error("Rust returned an invalid game log byte offset");
      this.offset = result.offset;
      const lines = splitLines(result.text);
      lines.pop(); // empty string after the final newline
      return lines;
    }

    const handle = await fs.promises.open(this.filePath, "r");
    try {
      const { size } = await handle.stat();
      if (size <= this.offset) return [];
      const buffer = Buffer.alloc(size - this.offset);
      const { bytesRead } = await handle.read(buffer, 0, buffer.length, this.offset);
      // Cut at the last newline byte so a multi-byte character is never split between reads.
      const chunk = buffer.subarray(0, bytesRead);
      const lastNewline = chunk.lastIndexOf(0x0a);
      if (lastNewline === -1) {
        // No complete line yet; leave the offset so the next poll re-reads the partial line.
        return [];
      }
      const complete = chunk.subarray(0, lastNewline + 1);
      this.offset += complete.length;
      const text = decodeLogBytes(complete);
      const lines = splitLines(text);
      lines.pop(); // empty string after the final newline
      return lines;
    } finally {
      await handle.close();
    }
  }

  private async poll() {
    if (this.isReading || this.isClosed) return;
    this.isReading = true;
    try {
      const { size } = await fs.promises.stat(this.filePath);
      if (size < this.offset) {
        const lines = await this.readFrom(0);
        if (!this.isClosed) (this.options.onReset ?? this.options.onAppend)(lines);
        return;
      }
      if (size === this.offset) return;
      const lines = await this.readNew();
      if (!this.isClosed && lines.length > 0) this.options.onAppend(lines);
    } catch {
      // The file may be mid-rotation or briefly locked; try again on the next tick.
    } finally {
      this.isReading = false;
    }
  }
}
