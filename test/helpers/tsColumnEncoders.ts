import {
  ENCODING_DICTIONARY,
  NUMERIC_ENCODING_FLOAT32,
  NUMERIC_ENCODING_FLOAT64,
  NUMERIC_ENCODING_INT_BITPACKED,
} from "../../src/vanillaDbCache/columnCodec";

/**
 * TEST-ONLY reference encoders for the vanilla DB cache columns. Production builds the caches in Rust
 * (docs/NATIVE.md, M6); these generate hand-made reader fixtures (including corrupted ones) and are the
 * source of the frozen goldens in test/fixtures/vanillaCacheGoldens.json.
 */

const MIN_I64 = -(1n << 63n);
const MAX_I64 = (1n << 63n) - 1n;

const toI64 = (value: bigint | number | string): bigint => {
  if (typeof value === "number") {
    if (!Number.isSafeInteger(value)) {
      throw new RangeError(`I64 Number input must be a safe integer: ${value}`);
    }
  } else if (typeof value === "string" && !/^-?\d+$/.test(value)) {
    throw new TypeError(`I64 string input must be a decimal integer: ${value}`);
  }

  const exact = typeof value === "bigint" ? value : BigInt(value);
  if (exact < MIN_I64 || exact > MAX_I64) throw new RangeError(`I64 value is out of range: ${exact}`);
  return exact;
};

/** Exact I64 encoding: u32 row count followed by signed little-endian 64-bit values. */
export const encodeI64Column = (values: readonly (bigint | number | string)[]): Uint8Array => {
  if (values.length > 0xffffffff) throw new RangeError(`I64 column has too many rows: ${values.length}`);
  const bytes = new Uint8Array(4 + values.length * 8);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  view.setUint32(0, values.length, true);
  values.forEach((value, index) => view.setBigInt64(4 + index * 8, toI64(value), true));
  return bytes;
};

/** Range a frame-of-reference integer column can span before bit packing stops paying. */
const MAX_BITPACKED_WIDTH = 32;

const varintSize = (value: number) => {
  let size = 1;
  let remaining = value;
  while (remaining >= 0x80) {
    remaining = Math.floor(remaining / 0x80);
    size++;
  }
  return size;
};

const writeVarint = (bytes: Uint8Array, offset: number, value: number): number => {
  let remaining = value;
  let position = offset;
  while (remaining >= 0x80) {
    bytes[position++] = (remaining & 0x7f) | 0x80;
    remaining = Math.floor(remaining / 0x80);
  }
  bytes[position++] = remaining;
  return position;
};

const packedByteLength = (count: number, bitWidth: number) => Math.ceil((count * bitWidth) / 8);

/**
 * Writes `bitWidth` bits, most significant first.
 *
 * Bits are laid out big-endian within each byte so that a value never has to be reassembled from
 * pieces that were written in a different order than they are read.
 */
const writeBits = (bytes: Uint8Array, bitOffset: number, value: number, bitWidth: number): void => {
  let remaining = bitWidth;
  let position = bitOffset;
  while (remaining > 0) {
    const byteIndex = position >>> 3;
    const bitInByte = position & 7;
    const writable = Math.min(8 - bitInByte, remaining);
    const shifted = Math.floor(value / Math.pow(2, remaining - writable)) & ((1 << writable) - 1);
    bytes[byteIndex] |= shifted << (8 - bitInByte - writable);
    position += writable;
    remaining -= writable;
  }
};

/** Bits needed to hold 0..span inclusive. Zero when every value is the same. */
const bitWidthFor = (span: number): number => {
  let width = 0;
  let remaining = span;
  while (remaining > 0) {
    width++;
    remaining = Math.floor(remaining / 2);
  }
  return width;
};

/**
 * -0 is deliberately not an integer here. It survives a float round-trip but not the subtract-the-
 * minimum arithmetic of the bit-packed path, and `Object.is` is the only way to tell it from 0.
 */
const isExactInteger = (value: number) => Number.isInteger(value) && !Object.is(value, -0);

export const encodeNumericColumn = (values: readonly number[]): Uint8Array => {
  const rowCount = values.length;

  let allIntegers = true;
  let allFloat32 = true;
  let minimum = Number.POSITIVE_INFINITY;
  let maximum = Number.NEGATIVE_INFINITY;
  for (const value of values) {
    if (allIntegers && !isExactInteger(value)) allIntegers = false;
    // fround is exact for anything a Float32Array can hold, so this is a round-trip test, not a guess.
    if (allFloat32 && Math.fround(value) !== value) allFloat32 = false;
    if (value < minimum) minimum = value;
    if (value > maximum) maximum = value;
  }

  const span = rowCount === 0 ? 0 : maximum - minimum;
  if (allIntegers && rowCount > 0 && span <= 0xffffffff) {
    const bitWidth = bitWidthFor(span);
    if (bitWidth <= MAX_BITPACKED_WIDTH) {
      const headerSize = varintSize(rowCount) + 1 + 8 + 1;
      const bytes = new Uint8Array(headerSize + packedByteLength(rowCount, bitWidth));
      let offset = writeVarint(bytes, 0, rowCount);
      bytes[offset++] = NUMERIC_ENCODING_INT_BITPACKED;
      new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).setFloat64(offset, minimum, true);
      offset += 8;
      bytes[offset++] = bitWidth;
      for (let row = 0; row < rowCount; row++) {
        writeBits(bytes, offset * 8 + row * bitWidth, values[row] - minimum, bitWidth);
      }
      return bytes;
    }
  }

  const useFloat32 = allFloat32 && rowCount > 0;
  const valueSize = useFloat32 ? 4 : 8;
  const bytes = new Uint8Array(varintSize(rowCount) + 1 + rowCount * valueSize);
  let offset = writeVarint(bytes, 0, rowCount);
  bytes[offset++] = useFloat32 ? NUMERIC_ENCODING_FLOAT32 : NUMERIC_ENCODING_FLOAT64;

  // DataView rather than a typed-array view: the payload starts at whatever offset the header ended
  // at, and a Float64Array cannot be created over an unaligned byte offset.
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  for (let row = 0; row < rowCount; row++) {
    if (useFloat32) view.setFloat32(offset + row * 4, values[row], true);
    else view.setFloat64(offset + row * 8, values[row], true);
  }
  return bytes;
};

/**
 * Encodes one string id per row, where the id is a rank in the shared string pool.
 *
 * The distinct ids are stored once, sorted and delta-coded, and each row gets a bit-packed index into
 * that list. A column of a few hundred distinct values across ten thousand rows therefore costs about
 * a byte a row rather than three.
 */
export const encodeDictionaryColumn = (poolIdsPerRow: readonly number[]): Uint8Array => {
  const rowCount = poolIdsPerRow.length;
  const distinctIds = Array.from(new Set(poolIdsPerRow)).sort((first, second) => first - second);
  const indexByPoolId = new Map(distinctIds.map((poolId, index) => [poolId, index]));
  const bitWidth = bitWidthFor(Math.max(0, distinctIds.length - 1));

  let dictionaryBytes = 0;
  let previousId = 0;
  for (const poolId of distinctIds) {
    dictionaryBytes += varintSize(poolId - previousId);
    previousId = poolId;
  }

  const headerSize = varintSize(rowCount) + 1 + varintSize(distinctIds.length) + dictionaryBytes + 1;
  const bytes = new Uint8Array(headerSize + packedByteLength(rowCount, bitWidth));

  let offset = writeVarint(bytes, 0, rowCount);
  bytes[offset++] = ENCODING_DICTIONARY;
  offset = writeVarint(bytes, offset, distinctIds.length);
  previousId = 0;
  for (const poolId of distinctIds) {
    offset = writeVarint(bytes, offset, poolId - previousId);
    previousId = poolId;
  }
  bytes[offset++] = bitWidth;

  for (let row = 0; row < rowCount; row++) {
    writeBits(bytes, offset * 8 + row * bitWidth, indexByPoolId.get(poolIdsPerRow[row])!, bitWidth);
  }
  return bytes;
};

