//! Shared by the S17-1a integration tests: the text decoder of the TypeScript, the faction mask walk over an
//! in-memory reader (the session code comes later) and the S17-0 canonical JSON.
#![allow(dead_code, reason = "each test binary uses a part of these helpers")]
use std::collections::{HashSet, VecDeque};

use serde_json::Value;
use whmm_core::js::cmp_utf16;
use whmm_core::sha256::sha256_hex;
use whmm_features::visuals::dependencies::{
    get_supported_visual_dependency_extension, get_supported_visual_references, get_visual_material_faction_textures,
    SupportedExtension,
};
use whmm_features::visuals::faction_mask::faction_mask_binding;
use whmm_features::visuals::normalize_pack_file_path;

/// `decodePackedAssetText`.
pub fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[..2] == [0xFF, 0xFE] {
        let (pairs, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = pairs.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 3 && bytes[..3] == [0xEF, 0xBB, 0xBF] {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// `normalizeAssetPath`.
pub fn normalize_asset_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// The walk of `getUnitPainterFactionMaskBindings` as the S17-0 harness records it (`maskPath`, not a URL).
pub fn mask_bindings(root: &str, read: &mut dyn FnMut(&str) -> Option<String>) -> Vec<Value> {
    let root = normalize_pack_file_path(root);
    let mut bindings = Vec::new();
    if root.is_empty() {
        return bindings;
    }
    let mut queue = VecDeque::from([root]);
    let mut seen = HashSet::new();
    let mut keys = HashSet::new();
    let walks = |e: Option<SupportedExtension>| {
        matches!(
            e,
            Some(
                SupportedExtension::VariantMeshDefinition
                    | SupportedExtension::WsModel
                    | SupportedExtension::XmlMaterial
            )
        )
    };
    while let Some(requested) = queue.pop_front() {
        let key = requested.to_lowercase();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let extension = get_supported_visual_dependency_extension(&requested);
        if !walks(extension) {
            continue;
        }
        let Some(text) = read(&requested).filter(|t| !t.is_empty()) else { continue };
        if extension == Some(SupportedExtension::XmlMaterial) {
            if let Some(t) = get_visual_material_faction_textures(&text) {
                if let (Some(base), Some(mask)) = (t.base_colour_path, t.mask_path) {
                    let binding = faction_mask_binding(&base, &mask);
                    if keys.insert(binding.binding_key.clone()) {
                        bindings.push(serde_json::json!({
                            "baseColourSourcePath": binding.base_colour_source_path,
                            "baseColourPreviewFileNames": binding.base_colour_preview_file_names,
                            "maskPath": normalize_asset_path(&binding.mask_path),
                        }));
                    }
                }
            }
        }
        for reference in get_supported_visual_references(&text) {
            if walks(get_supported_visual_dependency_extension(&reference)) {
                queue.push_back(reference);
            }
        }
    }
    bindings
}

/// `JSON.stringify` of a value with every object's keys sorted by UTF-16 code units (the S17-0 `canonicalJson`):
/// numbers print like `Number#toString`, a non-finite number as `null`.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            let x = n.as_f64().unwrap_or(f64::NAN);
            out.push_str(&if x.is_finite() { js_number(x) } else { "null".to_string() });
        }
        Value::String(s) => out.push_str(&serde_json::to_string(s).unwrap()),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_by(|a, b| cmp_utf16(a, b));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap());
                out.push(':');
                write_canonical(&map[key], out);
            }
            out.push('}');
        }
    }
}

pub fn canonical_sha(value: &Value) -> String {
    sha256_hex(canonical_json(value).as_bytes())
}

/// `Number#toString`. `whmm_core::js::number_to_string` agrees except on an exact tie between two shortest candidates
/// (`1.36048126220703125`, `0.071216583251953125`): ECMAScript picks the even digit (`...312`), Rust's shortest
/// formatting rounds up (`...313`).
/// Both parse back to the same double, so only text hashes notice; this copy resolves ties like V8.
pub fn js_number(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    let mut sci = format!("{a:e}");
    let count = sci.split_once('e').unwrap().0.chars().filter(|c| *c != '.').count();
    // The correctly rounded (half to even) number with the same digit count, when it still reads back as `a`.
    let rounded = format!("{a:.*e}", count - 1);
    if rounded != sci && rounded.parse::<f64>() == Ok(a) {
        sci = rounded;
    }
    let (mantissa, exp) = sci.split_once('e').unwrap();
    let all: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = all.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let k = digits.len() as i32;
    let n: i32 = exp.parse::<i32>().unwrap() + 1;
    let mut out = String::new();
    if v < 0.0 {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(digits);
    } else {
        let e = n - 1;
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
    }
    out
}
