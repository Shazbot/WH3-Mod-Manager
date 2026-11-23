/**
 * Encoding of one table column for the vanilla DB cache.
 *
 * Numeric types other than I64 use a narrow numeric codec, strings use a shared dictionary, and I64
 * uses a fixed-width signed encoding so every 64-bit value remains exact. The numeric codec picks the
 * narrowest representation that still round-trips exactly.
 *
 * Exactness is the whole point: the cache stands in for `readPack`, so a decoded cell has to equal the
 * one a real parse produces. Every choice here is made by checking the values rather than trusting the
 * declared field type, so a column whose contents do not match its type degrades to a wider encoding
 * instead of being silently mangled.
 */

export const NUMERIC_ENCODING_INT_BITPACKED = 0;
export const NUMERIC_ENCODING_FLOAT32 = 1;
export const NUMERIC_ENCODING_FLOAT64 = 2;
export const ENCODING_DICTIONARY = 3;

/** Exact I64 values as JSON-safe decimal strings. */
export const decodeI64Column = (bytes: Uint8Array): string[] => {
  if (bytes.length < 4) throw new Error("Truncated I64 column count");
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const count = view.getUint32(0, true);
  if (bytes.length !== 4 + count * 8) throw new Error("Invalid I64 column length");
  const values = new Array<string>(count);
  for (let index = 0; index < count; index++) {
    values[index] = view.getBigInt64(4 + index * 8, true).toString(10);
  }
  return values;
};

const readVarint = (bytes: Uint8Array, offset: number): [value: number, nextOffset: number] => {
  let value = 0;
  let scale = 1;
  let position = offset;
  for (;;) {
    const byte = bytes[position++];
    value += (byte & 0x7f) * scale;
    if ((byte & 0x80) === 0) return [value, position];
    scale *= 0x80;
  }
};

const readBits = (bytes: Uint8Array, bitOffset: number, bitWidth: number): number => {
  let remaining = bitWidth;
  let position = bitOffset;
  let value = 0;
  while (remaining > 0) {
    const byteIndex = position >>> 3;
    const bitInByte = position & 7;
    const readable = Math.min(8 - bitInByte, remaining);
    const chunk = (bytes[byteIndex] >>> (8 - bitInByte - readable)) & ((1 << readable) - 1);
    // Multiplied rather than shifted: a 32-bit width would overflow a signed shift.
    value = value * Math.pow(2, readable) + chunk;
    position += readable;
    remaining -= readable;
  }
  return value;
};

/**
 * Always a Float64Array, whatever the stored encoding. Exact I64 columns use `decodeI64Column` and do
 * not pass through this numeric path; this function also preserves the legacy GUI's Number view.
 */
export const decodeNumericColumn = (bytes: Uint8Array): Float64Array => {
  const [rowCount, afterRowCount] = readVarint(bytes, 0);
  const encoding = bytes[afterRowCount];
  let offset = afterRowCount + 1;
  const values = new Float64Array(rowCount);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);

  if (encoding === NUMERIC_ENCODING_INT_BITPACKED) {
    const minimum = view.getFloat64(offset, true);
    offset += 8;
    const bitWidth = bytes[offset++];
    for (let row = 0; row < rowCount; row++) {
      values[row] = minimum + readBits(bytes, offset * 8 + row * bitWidth, bitWidth);
    }
    return values;
  }

  if (encoding === NUMERIC_ENCODING_FLOAT32) {
    for (let row = 0; row < rowCount; row++) values[row] = view.getFloat32(offset + row * 4, true);
    return values;
  }

  if (encoding === NUMERIC_ENCODING_FLOAT64) {
    for (let row = 0; row < rowCount; row++) values[row] = view.getFloat64(offset + row * 8, true);
    return values;
  }

  throw new Error(`Unknown numeric column encoding: ${encoding}`);
};

/**
 * Just the distinct pool ids a column holds, in ascending order, without expanding the rows.
 *
 * What makes searching cheap: a column whose dictionary shares nothing with the query can be ruled out
 * after reading a few dozen varints, and its row data never has to be touched.
 */
export const decodeDictionaryColumnIds = (bytes: Uint8Array): Uint32Array | undefined => {
  const [, afterRowCount] = readVarint(bytes, 0);
  if (bytes[afterRowCount] !== ENCODING_DICTIONARY) {
    throw new Error(`Expected a dictionary column, got encoding ${bytes[afterRowCount]}`);
  }

  let offset = afterRowCount + 1;
  const [distinctCount, afterDistinctCount] = readVarint(bytes, offset);
  offset = afterDistinctCount;

  const distinctIds = new Uint32Array(distinctCount);
  let previousId = 0;
  for (let index = 0; index < distinctCount; index++) {
    // Undefined rather than nonsense when handed a truncated read: callers pass a bounded prefix of
    // the column to avoid pulling in row data they may not need, and have to be told when it was short.
    if (offset >= bytes.length) return undefined;
    const [delta, next] = readVarint(bytes, offset);
    previousId += delta;
    distinctIds[index] = previousId;
    offset = next;
  }
  return offset <= bytes.length ? distinctIds : undefined;
};

/** One pool id per row. Resolving those to strings is the caller's job, and is worth deferring. */
export const decodeDictionaryColumn = (bytes: Uint8Array): Uint32Array => {
  const [rowCount, afterRowCount] = readVarint(bytes, 0);
  const encoding = bytes[afterRowCount];
  if (encoding !== ENCODING_DICTIONARY) {
    throw new Error(`Expected a dictionary column, got encoding ${encoding}`);
  }

  let offset = afterRowCount + 1;
  const [distinctCount, afterDistinctCount] = readVarint(bytes, offset);
  offset = afterDistinctCount;

  const distinctIds = new Uint32Array(distinctCount);
  let previousId = 0;
  for (let index = 0; index < distinctCount; index++) {
    const [delta, next] = readVarint(bytes, offset);
    previousId += delta;
    distinctIds[index] = previousId;
    offset = next;
  }

  const bitWidth = bytes[offset++];
  const poolIds = new Uint32Array(rowCount);
  for (let row = 0; row < rowCount; row++) {
    poolIds[row] = distinctIds[readBits(bytes, offset * 8 + row * bitWidth, bitWidth)];
  }
  return poolIds;
};
