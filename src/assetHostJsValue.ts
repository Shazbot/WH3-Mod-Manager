/** Encodes values that JSON cannot preserve for the native WH3AssetHost adapter. */
export const encodeAssetHostValue = (value: unknown, buffers: Uint8Array[] = []): unknown => {
  if (value === undefined) return { $undefined: true };
  if (typeof value === "number" && (!Number.isFinite(value) || Object.is(value, -0))) {
    return { $number: Object.is(value, -0) ? "-0" : String(value) };
  }
  if (ArrayBuffer.isView(value)) {
    const view = value as ArrayBufferView;
    const bytes = new Uint8Array(view.buffer, view.byteOffset, view.byteLength);
    const index = buffers.push(bytes) - 1;
    return { $buffer: index };
  }
  if (Array.isArray(value)) return value.map((item) => encodeAssetHostValue(item, buffers));
  if (value && typeof value === "object") {
    const entries = Object.entries(value).map(([key, item]) => [key, encodeAssetHostValue(item, buffers)] as const);
    const encoded = Object.fromEntries(entries);
    if (entries.length === 1 && entries[0][0].startsWith("$")) return { $object: encoded };
    return encoded;
  }
  return value;
};

/** Restores JavaScript tags and buffer references in a native command result. */
export const decodeAssetHostValue = (value: unknown, buffers: readonly Uint8Array[] = []): unknown => {
  if (Array.isArray(value)) return value.map((item) => decodeAssetHostValue(item, buffers));
  if (!value || typeof value !== "object") return value;
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  if (keys.length === 1 && record.$undefined === true) return undefined;
  if (keys.length === 1 && typeof record.$number === "string") {
    switch (record.$number) {
      case "NaN":
        return Number.NaN;
      case "Infinity":
        return Number.POSITIVE_INFINITY;
      case "-Infinity":
        return Number.NEGATIVE_INFINITY;
      case "-0":
        return -0;
      default:
        return Number(record.$number);
    }
  }
  if (keys.length === 1 && typeof record.$buffer === "number") {
    const bytes = buffers[record.$buffer];
    if (!bytes) throw new Error(`Native command result referenced missing buffer ${record.$buffer}.`);
    return new Uint8Array(bytes.buffer as ArrayBuffer, bytes.byteOffset, bytes.byteLength);
  }
  if (keys.length === 1 && record.$object && typeof record.$object === "object") {
    return decodeAssetHostValue(record.$object, buffers);
  }
  return Object.fromEntries(keys.map((key) => [key, decodeAssetHostValue(record[key], buffers)]));
};

/**
 * The binary framing of the Tauri painter commands, the same in both directions (`asset_frame.rs` is the other end):
 * `[u32 LE header length][header JSON][attachment bytes]`, header `{...body, "buffers":[length, ...]}`. The attachments
 * are copied into the frame at once, so later changes to the caller's arrays do not reach the host.
 */
export const encodeAssetHostFrame = (body: Record<string, unknown>, buffers: readonly Uint8Array[]): Uint8Array => {
  const header = new TextEncoder().encode(
    JSON.stringify({ ...body, buffers: buffers.map((buffer) => buffer.byteLength) }),
  );
  const frame = new Uint8Array(buffers.reduce((total, buffer) => total + buffer.byteLength, 4 + header.byteLength));
  new DataView(frame.buffer).setUint32(0, header.byteLength, true);
  frame.set(header, 4);
  let offset = 4 + header.byteLength;
  for (const buffer of buffers) {
    frame.set(buffer, offset);
    offset += buffer.byteLength;
  }
  return frame;
};

/** Reads a response frame; every attachment gets its own `ArrayBuffer`, as Electron's IPC copies have. */
export const decodeAssetHostFrame = (data: ArrayBuffer): { result: unknown; buffers: Uint8Array[] } => {
  const headerLength = new DataView(data).getUint32(0, true);
  const header = JSON.parse(new TextDecoder().decode(new Uint8Array(data, 4, headerLength))) as {
    result: unknown;
    buffers: number[];
  };
  let offset = 4 + headerLength;
  const buffers = header.buffers.map((length) => {
    if (offset + length > data.byteLength) throw new Error("The native result is truncated.");
    const buffer = new Uint8Array(data.slice(offset, offset + length));
    offset += length;
    return buffer;
  });
  return { result: header.result, buffers };
};

/** The keys an opened painter project always has for the renderer, `undefined` when the pack does not say. */
export const fillPainterOpenKeys = (opened: unknown): unknown => {
  if (!opened || typeof opened !== "object" || Array.isArray(opened)) return opened;
  const project = (opened as { project?: any }).project;
  if (!project || typeof project !== "object") return opened;
  for (const key of ["usedColorHistory", "selectedColor", "factionScope"]) {
    if (!Object.hasOwn(project, key)) project[key] = undefined;
  }
  for (const layer of Array.isArray(project.layers) ? project.layers : []) {
    if (!layer || typeof layer !== "object") continue;
    for (const key of ["kind", "decal"]) if (!Object.hasOwn(layer, key)) layer[key] = undefined;
  }
  return opened;
};
