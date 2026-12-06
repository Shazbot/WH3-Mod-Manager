//! File framing of the vanilla DB cache (`WDBC` v4): port of `createVanillaDbCacheMeta`, `encodeVanillaDbCacheMeta`
//! (compact tuple JSON), `encodeVanillaDbCacheMetaBlock` (gzip level 9), `encodeVanillaDbCacheHeader`,
//! `assembleVanillaDbCacheBytes` and `buildCacheIdentityKey` (`src/vanillaDbCache/{build,format,rebuildPolicy}.ts`).
//!
//! The JSON text is byte-equal to what TypeScript writes (key order, dropped `undefined` fields, `null` holes in sparse
//! column tuples, `Number#toString` formatting); the gzip bytes are not (zlib-rs against Node's zlib), only what they
//! decode to.
use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use serde_json::Value;

use super::reader::{DbCacheIdentity, DbCacheMeta, FORMAT_VERSION, HEADER_BYTES};
use crate::js::number_to_string;

pub const SOURCE_FORMAT: &str = "packCore-exact";
pub const DECODER_REVISION: &str = "packCore-db-v2";

fn quote(text: &str) -> String {
    serde_json::to_string(text).expect("a string always serialises")
}

/// `JSON.stringify` of a number: `null` for NaN and the infinities.
fn number(value: f64) -> String {
    if value.is_finite() { number_to_string(value) } else { "null".to_string() }
}

/// `buildCacheIdentityKey` over loose parts: `JSON.stringify([game, dbPackPath, size, mtimeMs, mtimeNs, ctimeNs, dev,
/// ino, schemaHash, sourceFormat, decoderRevision])`; an absent field is `undefined`, which an array prints as `null`.
#[allow(clippy::too_many_arguments)]
fn key_of(
    game: Option<&str>,
    db_pack_path: Option<&str>,
    size: Option<f64>,
    mtime_ms: Option<f64>,
    texts: [Option<&str>; 4],
    schema_hash: Option<&str>,
    source_format: Option<&str>,
    decoder_revision: Option<&str>,
) -> String {
    let text = |value: Option<&str>| value.map_or_else(|| "null".to_string(), quote);
    let num = |value: Option<f64>| value.map_or_else(|| "null".to_string(), number);
    format!(
        "[{},{},{},{},{},{},{},{},{},{},{}]",
        text(game),
        text(db_pack_path),
        num(size),
        num(mtime_ms),
        text(texts[0]),
        text(texts[1]),
        text(texts[2]),
        text(texts[3]),
        text(schema_hash),
        text(source_format),
        text(decoder_revision),
    )
}

/// `buildCacheIdentityKey(identity)`.
pub fn identity_key(identity: &DbCacheIdentity) -> String {
    key_of(
        Some(&identity.game),
        Some(&identity.db_pack_path),
        Some(identity.db_pack_size),
        Some(identity.db_pack_mtime_ms),
        [
            identity.db_pack_mtime_ns.as_deref(),
            identity.db_pack_ctime_ns.as_deref(),
            identity.db_pack_dev.as_deref(),
            identity.db_pack_ino.as_deref(),
        ],
        Some(&identity.schema_hash),
        identity.source_format.as_deref(),
        identity.decoder_revision.as_deref(),
    )
}

/// `buildCacheIdentityKey(reader.meta)`: what `discardCorruptReader` records a failure under.
pub fn meta_identity_key(meta: &DbCacheMeta) -> String {
    key_of(
        meta.game.as_deref(),
        meta.db_pack_path.as_deref(),
        meta.db_pack_size,
        meta.db_pack_mtime_ms,
        [
            meta.db_pack_mtime_ns.as_deref(),
            meta.db_pack_ctime_ns.as_deref(),
            meta.db_pack_dev.as_deref(),
            meta.db_pack_ino.as_deref(),
        ],
        meta.schema_hash.as_deref(),
        meta.source_format.as_deref(),
        meta.decoder_revision.as_deref(),
    )
}

fn need<'a>(value: &'a Value, key: &str) -> Result<&'a Value, String> {
    value.get(key).ok_or_else(|| format!("built metadata has no {key}"))
}

fn need_number(value: &Value, key: &str) -> Result<String, String> {
    need(value, key)?.as_f64().map(number).ok_or_else(|| format!("built metadata {key} is not a number"))
}

/// `createVanillaDbCacheMeta` then `encodeVanillaDbCacheMeta`: the compact metadata JSON for the identity and the
/// builder's `{ payloadBytes, pool, tables }` (`BuildOutput::meta_json`).
pub fn encode_meta(identity: &DbCacheIdentity, built_json: &str) -> Result<String, String> {
    let built: Value = serde_json::from_str(built_json).map_err(|error| format!("built metadata is not JSON: {error}"))?;
    let pool = need(&built, "pool")?;
    let tables = need(&built, "tables")?.as_array().ok_or("built metadata tables is not an array")?;

    let mut field_types: Vec<&str> = Vec::new();
    let mut table_texts: Vec<String> = Vec::with_capacity(tables.len());
    for table in tables {
        let columns = need(table, "columns")?.as_array().ok_or("built table columns is not an array")?;
        let mut column_texts: Vec<String> = Vec::with_capacity(columns.len());
        for column in columns {
            let field_type = need(column, "fieldType")?.as_str().ok_or("built column fieldType is not a string")?;
            let index = match field_types.iter().position(|known| *known == field_type) {
                Some(index) => index,
                None => {
                    field_types.push(field_type);
                    field_types.len() - 1
                }
            };
            let is_key = column.get("isKey").and_then(Value::as_bool).unwrap_or(false);
            let has_presence = column.get("presentLength").is_some_and(|value| !value.is_null());
            let flags = u32::from(is_key) | (u32::from(has_presence) << 1);
            let mut parts = vec![
                quote(need(column, "name")?.as_str().ok_or("built column name is not a string")?),
                index.to_string(),
                need_number(column, "length")?,
                need_number(column, "checksum")?,
                flags.to_string(),
            ];
            let probe = column.get("probeChecksum").filter(|value| !value.is_null());
            if has_presence || probe.is_some() {
                // A sparse JavaScript array prints its holes as null.
                parts.push(if has_presence { need_number(column, "presentLength")? } else { "null".into() });
                parts.push(if has_presence {
                    column.get("presentChecksum").and_then(Value::as_f64).map_or_else(|| "null".into(), number)
                } else {
                    "null".into()
                });
            }
            if let Some(probe) = probe {
                parts.push(probe.as_f64().map_or_else(|| "null".into(), number));
            }
            column_texts.push(format!("[{}]", parts.join(",")));
        }
        table_texts.push(format!(
            "[{},{},{},{},{},[{}]]",
            quote(need(table, "packedFilePath")?.as_str().ok_or("built table packedFilePath is not a string")?),
            need_number(table, "rowCount")?,
            need_number(table, "schemaVersion")?,
            table.get("packedFileVersion").and_then(Value::as_f64).map_or_else(|| "null".into(), number),
            table.get("guid").and_then(Value::as_str).map_or_else(|| "null".into(), quote),
            column_texts.join(","),
        ));
    }

    let chunk_checksums = need(pool, "chunkChecksums")?.as_array().ok_or("built pool chunkChecksums is not an array")?;
    let chunk_text: Vec<String> =
        chunk_checksums.iter().map(|value| value.as_f64().map_or_else(|| "null".into(), number)).collect();

    let mut out = String::new();
    out.push_str(&format!(
        "{{\"game\":{},\"dbPackPath\":{},\"dbPackSize\":{},\"dbPackMtimeMs\":{}",
        quote(&identity.game),
        quote(&identity.db_pack_path),
        number(identity.db_pack_size),
        number(identity.db_pack_mtime_ms),
    ));
    for (key, value) in [
        ("dbPackMtimeNs", &identity.db_pack_mtime_ns),
        ("dbPackCtimeNs", &identity.db_pack_ctime_ns),
        ("dbPackDev", &identity.db_pack_dev),
        ("dbPackIno", &identity.db_pack_ino),
    ] {
        if let Some(value) = value {
            out.push_str(&format!(",\"{key}\":{}", quote(value)));
        }
    }
    out.push_str(&format!(",\"schemaHash\":{}", quote(&identity.schema_hash)));
    for (key, value) in [("sourceFormat", &identity.source_format), ("decoderRevision", &identity.decoder_revision)] {
        if let Some(value) = value {
            out.push_str(&format!(",\"{key}\":{}", quote(value)));
        }
    }
    out.push_str(&format!(
        ",\"payloadBytes\":{},\"fieldTypes\":[{}],\"pool\":[{},{},{},{},{},[{}]],\"tables\":[{}]}}",
        need_number(&built, "payloadBytes")?,
        field_types.iter().map(|field_type| quote(field_type)).collect::<Vec<_>>().join(","),
        need_number(pool, "length")?,
        need_number(pool, "count")?,
        need_number(pool, "checkpointsLength")?,
        need_number(pool, "checksum")?,
        need_number(pool, "checkpointsChecksum")?,
        chunk_text.join(","),
        table_texts.join(","),
    ));
    Ok(out)
}

/// `zlib.gzipSync(json, { level: 9 })`.
pub fn gzip_meta_block(compact_json: &str) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(9));
    encoder.write_all(compact_json.as_bytes()).map_err(|error| error.to_string())?;
    encoder.finish().map_err(|error| error.to_string())
}

/// `encodeVanillaDbCacheHeader`.
pub fn header(meta_block_length: u32) -> [u8; HEADER_BYTES] {
    let mut out = [0u8; HEADER_BYTES];
    out[..4].copy_from_slice(b"WDBC");
    out[4..8].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out[8..].copy_from_slice(&meta_block_length.to_le_bytes());
    out
}

/// `assembleVanillaDbCacheBytes` after `createVanillaDbCacheMeta`: header, gzipped compact metadata, payload.
pub fn assemble(identity: &DbCacheIdentity, built_json: &str, payload: &[u8]) -> Result<Vec<u8>, String> {
    let block = gzip_meta_block(&encode_meta(identity, built_json)?)?;
    let block_length = u32::try_from(block.len()).map_err(|_| "metadata block exceeds 4 GiB".to_string())?;
    let mut out = Vec::with_capacity(HEADER_BYTES + block.len() + payload.len());
    out.extend_from_slice(&header(block_length));
    out.extend_from_slice(&block);
    out.extend_from_slice(payload);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla_db_cache::reader::{decode_meta, gunzip};

    const GOLDEN: &str = include_str!("../../../../../test/fixtures/vanillaDbCacheFrameGolden.json");

    fn text(value: &Value, key: &str) -> Option<String> {
        value.get(key).and_then(Value::as_str).map(str::to_string)
    }

    fn identity_of(value: &Value) -> DbCacheIdentity {
        DbCacheIdentity {
            game: text(value, "game").unwrap(),
            db_pack_path: text(value, "dbPackPath").unwrap(),
            db_pack_size: value["dbPackSize"].as_f64().unwrap(),
            db_pack_mtime_ms: value["dbPackMtimeMs"].as_f64().unwrap(),
            db_pack_mtime_ns: text(value, "dbPackMtimeNs"),
            db_pack_ctime_ns: text(value, "dbPackCtimeNs"),
            db_pack_dev: text(value, "dbPackDev"),
            db_pack_ino: text(value, "dbPackIno"),
            schema_hash: text(value, "schemaHash").unwrap(),
            source_format: text(value, "sourceFormat"),
            decoder_revision: text(value, "decoderRevision"),
        }
    }

    /// TypeScript wrote these strings: the compact metadata JSON and the identity key must be byte-equal.
    #[test]
    fn meta_json_and_identity_key_equal_the_typescript_golden() {
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        let cases = golden["cases"].as_array().unwrap();
        assert_eq!(cases.len(), 3);
        for case in cases {
            let identity = identity_of(&case["identity"]);
            let built = case["built"].to_string();
            assert_eq!(encode_meta(&identity, &built).unwrap(), case["compactJson"].as_str().unwrap(), "{}", case["name"]);
            assert_eq!(identity_key(&identity), case["identityKey"].as_str().unwrap(), "{}", case["name"]);
        }
    }

    /// The Rust reader accepts the framed metadata and derives the offsets TypeScript wrote.
    #[test]
    fn framed_metadata_decodes_with_the_rust_reader() {
        let golden: Value = serde_json::from_str(GOLDEN).unwrap();
        let case = &golden["cases"][0];
        let identity = identity_of(&case["identity"]);
        let meta = decode_meta(case["compactJson"].as_str().unwrap()).expect("decodes");
        assert_eq!(meta.payload_bytes, 105);
        assert_eq!(meta.tables.len(), 3);
        assert_eq!(meta.tables[0].columns[2].present_offset, Some(71));
        assert_eq!(meta.tables[1].columns[1].probe_checksum, Some(20.0));
        let block = gzip_meta_block(&encode_meta(&identity, &case["built"].to_string()).unwrap()).unwrap();
        let again = decode_meta(&gunzip(&block).unwrap()).unwrap();
        assert_eq!(again.payload_bytes, 105);
    }

    #[test]
    fn header_layout() {
        assert_eq!(header(0x0102_0304), [b'W', b'D', b'B', b'C', 4, 0, 0, 0, 4, 3, 2, 1]);
    }
}
