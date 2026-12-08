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
      case "NaN": return Number.NaN;
      case "Infinity": return Number.POSITIVE_INFINITY;
      case "-Infinity": return Number.NEGATIVE_INFINITY;
      case "-0": return -0;
      default: return Number(record.$number);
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
