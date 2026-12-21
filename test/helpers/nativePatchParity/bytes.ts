import { createHash } from "node:crypto";

import type { Bytes } from "./types";

export const sha256Hex = (data: Uint8Array | string): string => createHash("sha256").update(data).digest("hex");

/** Text stays text; a Buffer is Base64. */
export const bytesOf = (value: string | Buffer | Uint8Array): Bytes =>
  typeof value === "string" ? { text: value } : { base64: Buffer.from(value).toString("base64") };

export const padded = (text: string, length: number, fill = " "): Bytes => ({ padded: { text, length, fill } });

export const resolveBytes = (bytes: Bytes, counter?: string): Buffer => {
  const substitute = (text: string) => (counter === undefined ? text : text.replaceAll("{i}", counter));
  if ("text" in bytes) return Buffer.from(substitute(bytes.text), "utf8");
  if ("base64" in bytes) return Buffer.from(bytes.base64, "base64");
  const text = Buffer.from(substitute(bytes.padded.text), "utf8");
  if (text.length > bytes.padded.length) throw new Error("padded text is longer than its length");
  return Buffer.concat([text, Buffer.alloc(bytes.padded.length - text.length, bytes.padded.fill)]);
};

export const counterText = (index: number) => String(index).padStart(4, "0");
