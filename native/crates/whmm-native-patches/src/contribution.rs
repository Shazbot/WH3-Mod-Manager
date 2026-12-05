//! `parseNativePatchFlowContribution` (`src/nativePatches/flowTemplate.ts`): a contribution entry (saved in a pack, or a
//! terminal flow's bytes) with its embedded template, its payloads and its normalised inputs.
use std::collections::HashMap;

use whmm_core::json::{Json, JsonObject};

use crate::hashing::{base64_decode_lenient, base64_encode, sha256_hex};
use crate::jsonparse::parse_json_without_duplicate_keys;
use crate::template::{self, exact_keys, expect_array, expect_integer, expect_object, normalize_inputs_raw, parse_template, Inputs, Template, CONTRIBUTION_FORMAT, MAX_CONTRIBUTION_BYTES};

const MAX_TEMPLATE_BYTES: usize = crate::manifest::MAX_MANIFEST_BYTES;
const MAX_TOTAL_PAYLOAD_BYTES: f64 = 512.0 * 1024.0 * 1024.0;
const MAX_INPUT_BYTES: f64 = 64.0 * 1024.0 * 1024.0;

type Res<T> = Result<T, String>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provenance {
    pub source_pack: String,
    pub flow_file: String,
    pub node_id: String,
}

pub struct ParsedContribution {
    pub template: Template,
    pub provenance: Provenance,
    /// Embedded payloads by lower-cased path, in file order.
    pub payload_by_path: Vec<(String, Vec<u8>)>,
    pub inputs: Inputs,
}

impl ParsedContribution {
    pub fn payload(&self, key: &str) -> Option<&Vec<u8>> {
        self.payload_by_path.iter().find(|(path, _)| path == key).map(|(_, bytes)| bytes)
    }

    /// `Buffer.byteLength(JSON.stringify(contribution.inputs))`.
    pub fn inputs_json_bytes(&self) -> usize {
        self.inputs.to_json().to_json_string().len()
    }

    pub fn input_rows(&self) -> usize {
        self.inputs.tables.iter().map(|(_, rows)| rows.len()).sum()
    }
}

/// A map keyed by lower-cased payload path, for lookups from the planner.
pub type PayloadMap = HashMap<String, Vec<u8>>;

/// `expectString`: a non-empty (after trim) string.
fn expect_string(value: Option<&Json>, at: &str) -> Res<String> {
    template::expect_string(value, at)
}

/// `decodeBase64`: canonical Base64 of at most `max_bytes` decoded bytes.
fn decode_base64(value: Option<&Json>, at: &str, max_bytes: usize) -> Res<Vec<u8>> {
    let canonical_text = Err(format!("{at}: expected canonical Base64"));
    let Some(Json::Str(text)) = value else { return canonical_text };
    if text.len() > max_bytes.div_ceil(3) * 4 || text.len() % 4 != 0 || text.bytes().any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))) {
        return canonical_text;
    }
    let bytes = base64_decode_lenient(text);
    if bytes.len() > max_bytes || base64_encode(&bytes) != *text {
        return Err(format!("{at}: invalid or oversized Base64"));
    }
    Ok(bytes)
}

/// `safeRelativePath`.
fn safe_relative_path(value: Option<&Json>, at: &str) -> Res<String> {
    let result = expect_string(value, at)?.replace('\\', "/");
    let bytes = result.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if result.starts_with('/') || drive || result.split('/').any(|part| part.is_empty() || part == "." || part == "..") || result.contains('\0') {
        return Err(format!("{at}: expected a normalized relative pack path"));
    }
    Ok(result)
}

/// `TextDecoder("utf-8", {fatal: true}).decode(bytes)`: the BOM is dropped, invalid UTF-8 throws.
fn decode_utf8_fatal(bytes: &[u8]) -> Res<&str> {
    let text = std::str::from_utf8(bytes).map_err(|_| "The encoded data was not valid for encoding utf-8".to_string())?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

fn string_of(value: Option<&Json>) -> Option<&str> {
    value.and_then(Json::as_str)
}

/// `parseNativePatchFlowContribution`.
pub fn parse_native_patch_flow_contribution(bytes: &[u8]) -> Res<ParsedContribution> {
    if bytes.len() > MAX_CONTRIBUTION_BYTES {
        return Err("native patch flow contribution exceeds the 160 MiB limit".into());
    }
    let parsed = decode_utf8_fatal(bytes).and_then(parse_json_without_duplicate_keys).and_then(|value| expect_object(Some(&value), "contribution").map(|_| ()).map(|()| value));
    let parsed = parsed.map_err(|message| format!("invalid native patch flow contribution: {message}"))?;
    let Json::Obj(root) = &parsed else { unreachable!() };
    exact_keys(root, &["format", "format_version", "template", "template_base64", "payloads", "inputs", "provenance"], &[], "contribution")?;
    if root.get("format") != Some(&Json::Str(CONTRIBUTION_FORMAT.into())) || root.get("format_version") != Some(&Json::Num(1.0)) {
        return Err("unsupported native patch flow contribution format/version".into());
    }
    let identity = expect_object(root.get("template"), "contribution.template")?;
    exact_keys(identity, &["id", "version", "fingerprint"], &[], "contribution.template")?;
    let template_bytes = decode_base64(root.get("template_base64"), "contribution.template_base64", MAX_TEMPLATE_BYTES)?;
    let template = parse_template(&template_bytes)?;
    if string_of(identity.get("id")) != Some(template.id.as_str()) || string_of(identity.get("version")) != Some(template.version.as_str()) || string_of(identity.get("fingerprint")) != Some(template.fingerprint.as_str()) {
        return Err("contribution template identity or fingerprint does not match its embedded template".into());
    }
    let provenance = expect_object(root.get("provenance"), "contribution.provenance")?;
    exact_keys(provenance, &["sourcePack", "flowFile", "nodeId"], &[], "contribution.provenance")?;
    let mut payload_by_path: Vec<(String, Vec<u8>)> = Vec::new();
    let mut payload_bytes = 0.0;
    for (index, raw) in expect_array(root.get("payloads"), "contribution.payloads")?.iter().enumerate() {
        let at = format!("contribution.payloads[{index}]");
        let item = expect_object(Some(raw), &at)?;
        exact_keys(item, &["path", "sha256", "size", "base64"], &[], &at)?;
        let path = safe_relative_path(item.get("path"), &format!("{at}.path"))?;
        let expected_hash = expect_string(item.get("sha256"), &format!("{at}.sha256"))?.to_lowercase();
        if expected_hash.len() != 64 || !expected_hash.bytes().all(|byte| matches!(byte, b'a'..=b'f' | b'0'..=b'9')) {
            return Err(format!("{at}.sha256: invalid SHA-256"));
        }
        let size = expect_integer(item.get("size"), &format!("{at}.size"), 0.0, MAX_TOTAL_PAYLOAD_BYTES)?;
        let payload = decode_base64(item.get("base64"), &format!("{at}.base64"), MAX_INPUT_BYTES as usize)?;
        if payload.len() as f64 != size || sha256_hex(&payload) != expected_hash {
            return Err(format!("{at}: payload size or hash mismatch"));
        }
        payload_bytes += payload.len() as f64;
        if payload_bytes > MAX_TOTAL_PAYLOAD_BYTES || payload_bytes > MAX_INPUT_BYTES {
            return Err("contribution payloads exceed the aggregate size limit".into());
        }
        let key = path.to_lowercase();
        if payload_by_path.iter().any(|(existing, _)| *existing == key) {
            return Err(format!("duplicate contribution payload path '{path}'"));
        }
        payload_by_path.push((key, payload));
    }
    let mut expected_paths: Vec<(String, String)> = Vec::new();
    for block in template.native_patch.get("blocks").and_then(Json::as_arr).into_iter().flatten() {
        let Some(Json::Obj(source)) = block.get("source") else { continue };
        if !source.contains_key("file") {
            continue;
        }
        let block_id = block.get("id").map(Json::to_js_string).unwrap_or_default();
        let path = safe_relative_path(source.get("file"), &format!("native_patch.blocks.{block_id}.source.file"))?;
        let key = path.to_lowercase();
        let hash = source.get("sha256").map(Json::to_js_string).unwrap_or_default().to_lowercase();
        match expected_paths.iter().find(|(existing, _)| *existing == key) {
            Some((_, existing_hash)) if *existing_hash != hash => return Err(format!("template reuses payload path '{path}' with conflicting hashes")),
            Some(_) => {}
            None => expected_paths.push((key, hash)),
        }
    }
    if expected_paths.len() != payload_by_path.len() {
        return Err("contribution payload set does not match the template's file blocks".into());
    }
    for (path, expected_hash) in &expected_paths {
        let payload = payload_by_path.iter().find(|(key, _)| key == path).map(|(_, bytes)| bytes);
        if payload.is_none_or(|payload| sha256_hex(payload) != *expected_hash) {
            return Err(format!("contribution is missing or has an invalid template payload '{path}'"));
        }
    }
    let raw_inputs = expect_object(root.get("inputs"), "contribution.inputs")?;
    exact_keys(raw_inputs, &["scalars", "tables"], &[], "contribution.inputs")?;
    let inputs = normalize_inputs_raw(&template, raw_inputs.get("scalars"), raw_inputs.get("tables"))?;
    let provenance = Provenance {
        source_pack: expect_string(provenance.get("sourcePack"), "contribution.provenance.sourcePack")?,
        flow_file: expect_string(provenance.get("flowFile"), "contribution.provenance.flowFile")?,
        node_id: expect_string(provenance.get("nodeId"), "contribution.provenance.nodeId")?,
    };
    Ok(ParsedContribution { template, provenance, payload_by_path, inputs })
}

/// The `provenance.sourcePack` of a contribution that failed to parse (the name its error is attributed to), when the raw
/// JSON still holds one.
pub fn raw_source_mod_name(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let root = parse_json_without_duplicate_keys(&text).ok()?;
    let root: &JsonObject = root.as_obj()?;
    root.get("provenance")?.as_obj()?.get("sourcePack")?.as_str().map(str::to_string)
}
