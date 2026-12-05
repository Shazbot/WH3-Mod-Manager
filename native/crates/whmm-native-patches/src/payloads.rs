//! `resolveBlockBytes`, `materializeParameters` and `loadCandidatePayloads` of `planner.ts`: the bytes of every block of
//! a selected package, with its parameters written into them.
use std::collections::HashMap;

use whmm_core::js::lower;
use whmm_core::json::{Json, JsonObject};

use crate::compose::{package_id, validate_fixup_and_parameter_fields, validate_reference_symbols};
use crate::discovery::{posix_normalize, Candidate};
use crate::hashing::{base64_encode, sha256_hex};
use crate::jsx::{array, get, has, hex_bytes, js_string, latin1_bytes, number, pack_file_key, text};
use crate::plan::PlanContext;

pub const MAX_TOTAL_PAYLOAD_BYTES: f64 = 512.0 * 1024.0 * 1024.0;

type Res<T> = Result<T, String>;

/// One block of a prepared package. The bytes stay in memory (a diagnostic view only reports their size and hash).
#[derive(Debug, Clone)]
pub struct PreparedBlock {
    pub id: String,
    pub size: f64,
    pub alignment: f64,
    pub protection: String,
    pub bytes: Vec<u8>,
}

/// `NativePatchPreparedPackage`.
#[derive(Debug, Clone)]
pub struct PreparedPackage {
    pub manifest_path: String,
    pub source_pack_path: String,
    pub source_pack_paths: Option<Vec<String>>,
    pub source_mod_name: Option<String>,
    pub content_hash: String,
    pub manifest: Json,
    pub blocks: Vec<PreparedBlock>,
}

fn posix_dirname(path: &str) -> String {
    match path.trim_end_matches('/').rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(at) => path[..at].to_string(),
    }
}

/// `path.posix.join`: the non-empty parts joined with `/`, then normalised.
fn posix_join(first: &str, second: &str) -> String {
    let parts: Vec<&str> = [first, second].into_iter().filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        ".".into()
    } else {
        posix_normalize(&parts.join("/"))
    }
}

/// `resolvePayloadPath`.
fn resolve_payload_path(manifest_path: &str, relative_path: &str) -> Res<String> {
    let result = posix_normalize(&posix_join(&posix_dirname(manifest_path), relative_path));
    if result == ".." || result.starts_with("../") || result.starts_with('/') {
        return Err(format!("payload path escapes its manifest directory: {relative_path}"));
    }
    Ok(result)
}

/// `decodeBase64Strict`: RFC 4648 with canonical padding and no stray bits.
fn decode_base64_strict(value: &str, at: &str) -> Res<Vec<u8>> {
    let bytes = value.as_bytes();
    let symbol = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/';
    let shape_ok = bytes.len().is_multiple_of(4) && {
        let body = match bytes {
            [.., a, b, b'=', b'='] if symbol(a) && symbol(b) => &bytes[..bytes.len() - 4],
            [.., a, b, c, b'='] if symbol(a) && symbol(b) && symbol(c) => &bytes[..bytes.len() - 4],
            _ => bytes,
        };
        body.iter().all(symbol)
    };
    if !shape_ok {
        return Err(format!("{at}: invalid RFC 4648 Base64 encoding"));
    }
    let decoded = crate::hashing::base64_decode_lenient(value);
    if base64_encode(&decoded) != value {
        return Err(format!("{at}: Base64 is not canonically padded"));
    }
    Ok(decoded)
}

/// `resolveBlockBytes`.
fn resolve_block_bytes(candidate: &Candidate, block: &Json, context: &PlanContext) -> Res<Vec<u8>> {
    let manifest_id = package_id(&candidate.manifest);
    let block_id = js_string(get(block, "id"));
    let size = number(block, "size").unwrap_or(f64::NAN);
    let source = get(block, "source").unwrap_or(&Json::Null);
    let source_hash = || lower(&js_string(get(source, "sha256")));
    let result: Vec<u8>;
    if has(source, "file") {
        let file = js_string(get(source, "file"));
        let virtual_path = resolve_payload_path(&candidate.manifest_path, &file)?;
        let embedded = candidate.flow.as_ref().and_then(|flow| flow.payloads.iter().find(|(path, _)| *path == lower(&file.replace('\\', "/"))).map(|(_, bytes)| bytes));
        if let Some(embedded) = embedded {
            if embedded.len() as f64 != size || sha256_hex(embedded) != source_hash() {
                return Err(format!("{manifest_id}: embedded contribution payload mismatch for {virtual_path}"));
            }
            return Ok(embedded.clone());
        }
        let key = pack_file_key(&virtual_path);
        let entries: Vec<_> = candidate.pack.entries.iter().filter(|entry| pack_file_key(&entry.name) == key).collect();
        if entries.len() != 1 {
            return Err(format!("{manifest_id}: payload {virtual_path} in {} must resolve to exactly one pack entry (found {})", candidate.pack.path, entries.len()));
        }
        result = context.read_entry(&candidate.pack.path, entries[0], size, Some(size))?;
        if sha256_hex(&result) != source_hash() {
            return Err(format!("{manifest_id}: payload hash mismatch for {virtual_path}"));
        }
    } else if has(source, "base64") {
        result = decode_base64_strict(&js_string(get(source, "base64")), &format!("{manifest_id}.{block_id}"))?;
        if sha256_hex(&result) != source_hash() {
            return Err(format!("{manifest_id}: Base64 payload hash mismatch for block {block_id}"));
        }
    } else if has(source, "hex") {
        result = hex_bytes(&js_string(get(source, "hex")));
        if get(source, "sha256").is_some_and(Json::is_truthy) && sha256_hex(&result) != source_hash() {
            return Err(format!("{manifest_id}: hex payload hash mismatch for block {block_id}"));
        }
    } else {
        result = vec![0u8; size as usize];
    }
    if result.len() as f64 != size {
        return Err(format!("{manifest_id}: block {block_id} has {} bytes, expected {}", result.len(), whmm_core::js::number_to_string(size)));
    }
    Ok(result)
}

/// `Buffer#copy(target, offset)`: copies what fits.
fn copy_into(target: &mut [u8], offset: usize, data: &[u8]) {
    if offset >= target.len() {
        return;
    }
    let count = data.len().min(target.len() - offset);
    target[offset..offset + count].copy_from_slice(&data[..count]);
}

/// `buf.fill(0, start, end)` within the buffer.
fn zero_fill(target: &mut [u8], start: usize, end: usize) {
    let end = end.min(target.len());
    if start < end {
        target[start..end].fill(0);
    }
}

fn offset_of(field: &Json) -> usize {
    number(field, "offset").unwrap_or(0.0) as usize
}

/// A `Buffer.write*LE` outside its range throws `ERR_OUT_OF_RANGE`; the manifest validation keeps every value inside.
fn write_checked(blocks: &mut HashMap<String, Vec<u8>>, field: &Json, bytes: &[u8]) -> Res<()> {
    let block = blocks.get_mut(&js_string(get(field, "block"))).ok_or("block bytes are missing")?;
    let offset = offset_of(field);
    if offset + bytes.len() > block.len() {
        return Err("The value of \"offset\" is out of range.".into());
    }
    block[offset..offset + bytes.len()].copy_from_slice(bytes);
    Ok(())
}

fn num_of(value: Option<&Json>) -> f64 {
    match value {
        Some(Json::Num(number)) => *number,
        Some(Json::Bool(flag)) => f64::from(u8::from(*flag)),
        _ => f64::NAN,
    }
}

/// `materializeParameters`: every parameter's override (an own property of `overrides`) or default, written little-endian.
pub fn materialize_parameters(manifest: &Json, blocks: &mut HashMap<String, Vec<u8>>, overrides: &JsonObject) -> Res<()> {
    for parameter in array(manifest, "parameters") {
        let id = js_string(get(parameter, "id"));
        let value = if overrides.contains_key(&id) { overrides.get(&id) } else { get(parameter, "default") };
        let truthy = value.is_some_and(Json::is_truthy);
        match text(parameter, "type").unwrap_or("") {
            "bool" => write_checked(blocks, get(parameter, "at").unwrap_or(&Json::Null), &[u8::from(truthy)])?,
            "u32" => {
                let number = num_of(value);
                if !(0.0..=4_294_967_295.0).contains(&number) || number.fract() != 0.0 {
                    return Err(format!("The value of \"value\" is out of range. It must be >= 0 and <= 4294967295. Received {}", whmm_core::js::number_to_string(number)));
                }
                write_checked(blocks, get(parameter, "at").unwrap_or(&Json::Null), &(number as u32).to_le_bytes())?;
            }
            "i32" => {
                let number = num_of(value);
                if !(-2_147_483_648.0..=2_147_483_647.0).contains(&number) || number.fract() != 0.0 {
                    return Err(format!("The value of \"value\" is out of range. It must be >= -2147483648 and <= 2147483647. Received {}", whmm_core::js::number_to_string(number)));
                }
                write_checked(blocks, get(parameter, "at").unwrap_or(&Json::Null), &(number as i32).to_le_bytes())?;
            }
            "f32" => write_checked(blocks, get(parameter, "at").unwrap_or(&Json::Null), &(num_of(value) as f32).to_le_bytes())?,
            "ascii_key_list" => {
                let count_at = get(parameter, "count_at").unwrap_or(&Json::Null);
                let entries_at = get(parameter, "entries_at").unwrap_or(&Json::Null);
                let mut keys: Vec<&str> = Vec::new();
                for key in value.and_then(Json::as_arr).map_or(&[][..], Vec::as_slice) {
                    let key = key.as_str().unwrap_or("");
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                write_checked(blocks, count_at, &(keys.len() as u32).to_le_bytes())?;
                let slot = number(parameter, "max_key_bytes").unwrap_or(0.0) as usize + 1;
                let capacity = number(parameter, "capacity").unwrap_or(0.0) as usize;
                let entries = blocks.get_mut(&js_string(get(entries_at, "block"))).ok_or("block bytes are missing")?;
                let start = offset_of(entries_at);
                zero_fill(entries, start, start + capacity * slot);
                for (index, key) in keys.iter().enumerate() {
                    copy_into(entries, start + index * slot, &latin1_bytes(key));
                }
            }
            "table" => {
                let rows = value.and_then(Json::as_arr).map_or(&[][..], Vec::as_slice);
                let capacity = number(parameter, "capacity").unwrap_or(0.0);
                if rows.len() as f64 > capacity {
                    return Err(format!("parameter '{id}' exceeds table capacity"));
                }
                let count_at = get(parameter, "count_at").unwrap_or(&Json::Null);
                let entries_at = get(parameter, "entries_at").unwrap_or(&Json::Null);
                let columns = array(parameter, "columns");
                let row_bytes: usize = columns.iter().map(|column| if text(column, "type") == Some("ascii") { number(column, "max_bytes").unwrap_or(0.0) as usize + 1 } else { 4 }).sum();
                let start = offset_of(entries_at);
                {
                    let entries = blocks.get_mut(&js_string(get(entries_at, "block"))).ok_or("block bytes are missing")?;
                    zero_fill(entries, start, start + capacity as usize * row_bytes);
                }
                write_checked(blocks, count_at, &(rows.len() as u32).to_le_bytes())?;
                let entries = blocks.get_mut(&js_string(get(entries_at, "block"))).ok_or("block bytes are missing")?;
                for (row_index, row) in rows.iter().enumerate() {
                    let mut offset = start + row_index * row_bytes;
                    for column in columns {
                        let cell = get(row, &js_string(get(column, "name")));
                        let kind = text(column, "type").unwrap_or("");
                        let range_error = |kind: &str, cell: f64| format!("The value of \"value\" is out of range for {kind}. Received {}", whmm_core::js::number_to_string(cell));
                        match kind {
                            "ascii" => {
                                copy_into(entries, offset, &latin1_bytes(cell.and_then(Json::as_str).unwrap_or("")));
                                offset += number(column, "max_bytes").unwrap_or(0.0) as usize + 1;
                                continue;
                            }
                            "bool" => copy_into(entries, offset, &[u8::from(cell.is_some_and(Json::is_truthy))]),
                            "u32" => {
                                let cell = num_of(cell);
                                if !(0.0..=4_294_967_295.0).contains(&cell) || cell.fract() != 0.0 {
                                    return Err(range_error("u32", cell));
                                }
                                copy_into(entries, offset, &(cell as u32).to_le_bytes());
                            }
                            "i32" => {
                                let cell = num_of(cell);
                                if !(-2_147_483_648.0..=2_147_483_647.0).contains(&cell) || cell.fract() != 0.0 {
                                    return Err(range_error("i32", cell));
                                }
                                copy_into(entries, offset, &(cell as i32).to_le_bytes());
                            }
                            _ => copy_into(entries, offset, &(num_of(cell) as f32).to_le_bytes()),
                        }
                        // Table cells use a 4-byte stride; the three bytes after a bool are zero padding.
                        offset += 4;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `loadCandidatePayloads`.
pub fn load_candidate_payloads(candidate: &Candidate, context: &PlanContext) -> Res<PreparedPackage> {
    validate_reference_symbols(&candidate.manifest)?;
    validate_fixup_and_parameter_fields(&candidate.manifest)?;
    let mut total_bytes = 0.0;
    let mut decoded: HashMap<String, Vec<u8>> = HashMap::new();
    for block in array(&candidate.manifest, "blocks") {
        total_bytes += number(block, "size").unwrap_or(f64::NAN);
        if total_bytes > MAX_TOTAL_PAYLOAD_BYTES {
            return Err("selected native patch payloads exceed the 512 MiB total limit".into());
        }
        let bytes = resolve_block_bytes(candidate, block, context)?;
        decoded.insert(js_string(get(block, "id")), bytes);
    }
    let no_overrides = JsonObject::new();
    let overrides = candidate.flow.as_ref().map_or(&no_overrides, |flow| &flow.resolved_parameter_values);
    materialize_parameters(&candidate.manifest, &mut decoded, overrides)?;
    let mut blocks = Vec::new();
    for block in array(&candidate.manifest, "blocks") {
        let id = js_string(get(block, "id"));
        // `decodedBlockBytes.get(block.id)!`: a repeated id reads the last bytes decoded under it.
        let bytes = decoded.get(&id).cloned().unwrap_or_default();
        blocks.push(PreparedBlock {
            id,
            size: number(block, "size").unwrap_or(f64::NAN),
            alignment: number(block, "alignment").unwrap_or(f64::NAN),
            protection: js_string(get(block, "protection")),
            bytes,
        });
    }
    Ok(PreparedPackage {
        manifest_path: candidate.manifest_path.clone(),
        source_pack_path: candidate.pack.path.clone(),
        source_pack_paths: candidate.flow.as_ref().map(|flow| flow.source_pack_paths.clone()),
        source_mod_name: candidate.pack.display_name.clone(),
        content_hash: sha256_hex(&candidate.raw_manifest),
        manifest: candidate.manifest.clone(),
        blocks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(parameters: &str) -> Json {
        let text = format!(
            r#"{{"blocks":[{{"id":"b","size":64,"alignment":16,"protection":"rw","source":{{"zero":true}}}}],"parameters":{parameters}}}"#
        );
        crate::jsonparse::parse_json_without_duplicate_keys(&text).unwrap()
    }

    fn block_bytes(manifest: &Json, overrides: &JsonObject) -> Vec<u8> {
        let mut blocks = HashMap::from([("b".to_string(), vec![0xaau8; 64])]);
        materialize_parameters(manifest, &mut blocks, overrides).unwrap();
        blocks.remove("b").unwrap()
    }

    #[test]
    fn scalars_are_written_little_endian_with_f32_rounded_to_nearest_even() {
        let parameters = r#"[
            {"id":"flag","type":"bool","at":{"block":"b","offset":0},"default":true},
            {"id":"u","type":"u32","at":{"block":"b","offset":4},"default":4294967295},
            {"id":"i","type":"i32","at":{"block":"b","offset":8},"default":-2},
            {"id":"f","type":"f32","at":{"block":"b","offset":12},"default":0.1}
        ]"#;
        let bytes = block_bytes(&manifest(parameters), &JsonObject::new());
        assert_eq!(bytes[0], 1);
        assert_eq!(&bytes[4..8], &[0xff; 4]);
        assert_eq!(&bytes[8..12], &(-2i32).to_le_bytes());
        // 0.1 as a float32 is 0x3dcccccd
        assert_eq!(&bytes[12..16], &0x3dcc_cccdu32.to_le_bytes());
        // 16777217 is exactly between two float32 values; ties round to the even mantissa (16777216)
        let mut overrides = JsonObject::new();
        overrides.insert("f", Json::Num(16_777_217.0));
        overrides.insert("flag", Json::Bool(false));
        let bytes = block_bytes(&manifest(parameters), &overrides);
        assert_eq!(&bytes[12..16], &16_777_216f32.to_le_bytes());
        assert_eq!(bytes[0], 0);
        // bytes outside the written fields keep their value
        assert_eq!(bytes[1], 0xaa);
    }

    #[test]
    fn key_lists_dedupe_in_first_seen_order_and_write_latin1_into_zeroed_slots() {
        let parameters = r#"[{"id":"keys","type":"ascii_key_list","count_at":{"block":"b","offset":0},"entries_at":{"block":"b","offset":4},"capacity":3,"max_key_bytes":4,"default":["ab","c","ab","\u00e9"]}]"#;
        let bytes = block_bytes(&manifest(parameters), &JsonObject::new());
        assert_eq!(&bytes[0..4], &3u32.to_le_bytes());
        assert_eq!(&bytes[4..9], b"ab\0\0\0");
        assert_eq!(&bytes[9..14], b"c\0\0\0\0");
        assert_eq!(&bytes[14..19], &[0xe9, 0, 0, 0, 0]);
        // everything of the 3 slots is rewritten; the byte after them is untouched
        assert_eq!(bytes[19], 0xaa);
    }

    #[test]
    fn table_rows_use_a_four_byte_stride_for_numbers_and_bools_and_refuse_overflow() {
        let parameters = r#"[{"id":"rows","type":"table","count_at":{"block":"b","offset":0},"entries_at":{"block":"b","offset":4},"capacity":2,
            "columns":[{"name":"k","type":"ascii","max_bytes":3},{"name":"on","type":"bool"},{"name":"n","type":"i32"}],"default":[]}]"#;
        let rows = crate::jsonparse::parse_json_without_duplicate_keys(r#"[{"k":"ab","on":true,"n":-1},{"k":"c","on":false,"n":7}]"#).unwrap();
        let mut overrides = JsonObject::new();
        overrides.insert("rows", rows);
        let bytes = block_bytes(&manifest(parameters), &overrides);
        assert_eq!(&bytes[0..4], &2u32.to_le_bytes());
        // row stride 4 + 4 + 4 = 12: "ab\0\0", 01 00 00 00, -1
        assert_eq!(&bytes[4..8], b"ab\0\0");
        assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
        assert_eq!(&bytes[12..16], &(-1i32).to_le_bytes());
        assert_eq!(&bytes[16..20], b"c\0\0\0");
        assert_eq!(&bytes[24..28], &7i32.to_le_bytes());
        let too_many = crate::jsonparse::parse_json_without_duplicate_keys(r#"[{},{},{}]"#).unwrap();
        let mut overrides = JsonObject::new();
        overrides.insert("rows", too_many);
        let mut blocks = HashMap::from([("b".to_string(), vec![0u8; 64])]);
        assert_eq!(materialize_parameters(&manifest(parameters), &mut blocks, &overrides).unwrap_err(), "parameter 'rows' exceeds table capacity");
    }

    #[test]
    fn payload_paths_resolve_inside_the_manifest_directory() {
        assert_eq!(resolve_payload_path("whmm_patches/m.wh3patch.json", "bin/x.bin").unwrap(), "whmm_patches/bin/x.bin");
        assert_eq!(resolve_payload_path("whmm_patches/a/m.wh3patch.json", "../x.bin").unwrap(), "whmm_patches/x.bin");
        assert_eq!(resolve_payload_path("whmm_patches/m.wh3patch.json", "../../x.bin").unwrap_err(), "payload path escapes its manifest directory: ../../x.bin");
        assert_eq!(resolve_payload_path("whmm_patches/m.wh3patch.json", "/x.bin").unwrap(), "whmm_patches/x.bin");
    }

    #[test]
    fn strict_base64_demands_canonical_padding() {
        assert_eq!(decode_base64_strict("TWFu", "w").unwrap(), b"Man");
        assert_eq!(decode_base64_strict("TQ==", "w").unwrap(), b"M");
        assert_eq!(decode_base64_strict("", "w").unwrap(), b"");
        assert_eq!(decode_base64_strict("TQ=", "w").unwrap_err(), "w: invalid RFC 4648 Base64 encoding");
        assert_eq!(decode_base64_strict("TQ==TQ==", "w").unwrap_err(), "w: invalid RFC 4648 Base64 encoding");
        // "TR==" is well formed but leaves non-zero trailing bits
        assert_eq!(decode_base64_strict("TR==", "w").unwrap_err(), "w: Base64 is not canonically padded");
    }
}
