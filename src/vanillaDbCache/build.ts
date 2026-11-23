import {
  VanillaDbCacheIdentity,
  VanillaDbCacheMeta,
  encodeVanillaDbCacheHeader,
  encodeVanillaDbCacheMetaBlock,
} from "./format";

export interface BuildVanillaDbCacheResult {
  bytes: Uint8Array;
  meta: VanillaDbCacheMeta;
  /** Packed files left out, with why. A table with no schema cannot be stored or read back. */
  skipped: Array<{ packedFilePath: string; reason: string }>;
}

/** The metadata: build-dependent parts plus the identity fields, set only when present. */
export const createVanillaDbCacheMeta = (
  identity: VanillaDbCacheIdentity,
  built: Pick<VanillaDbCacheMeta, "payloadBytes" | "pool" | "tables">,
): VanillaDbCacheMeta => {
  const meta: VanillaDbCacheMeta = {
    game: identity.game,
    payloadBytes: built.payloadBytes,
    dbPackPath: identity.dbPackPath,
    dbPackSize: identity.dbPackSize,
    dbPackMtimeMs: identity.dbPackMtimeMs,
    schemaHash: identity.schemaHash,
    pool: built.pool,
    tables: built.tables,
  };
  if (identity.dbPackMtimeNs !== undefined) meta.dbPackMtimeNs = identity.dbPackMtimeNs;
  if (identity.dbPackCtimeNs !== undefined) meta.dbPackCtimeNs = identity.dbPackCtimeNs;
  if (identity.dbPackDev !== undefined) meta.dbPackDev = identity.dbPackDev;
  if (identity.dbPackIno !== undefined) meta.dbPackIno = identity.dbPackIno;
  if (identity.sourceFormat !== undefined) meta.sourceFormat = identity.sourceFormat;
  if (identity.decoderRevision !== undefined) meta.decoderRevision = identity.decoderRevision;
  return meta;
};

/** Frames a payload: header, gzipped metadata block, then the payload sections in order. */
export const assembleVanillaDbCacheBytes = (
  meta: VanillaDbCacheMeta,
  sections: readonly Uint8Array[],
): Uint8Array => {
  const metaJson = encodeVanillaDbCacheMetaBlock(meta);
  const header = encodeVanillaDbCacheHeader(metaJson.length);
  const payloadBytes = sections.reduce((total, section) => total + section.length, 0);

  const bytes = new Uint8Array(header.length + metaJson.length + payloadBytes);
  bytes.set(header, 0);
  bytes.set(metaJson, header.length);
  let offset = header.length + metaJson.length;
  for (const section of sections) {
    bytes.set(section, offset);
    offset += section.length;
  }
  return bytes;
};
