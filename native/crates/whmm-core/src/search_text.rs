//! What the global search engine (`whmm-search`) shares with the JavaScript it replaced: the packed file
//! classification (`isTextPackedFilePath`, the rigid model suffix, the key `name.replace(/\//g, "\\").toLowerCase()`)
//! and the ECMAScript non-unicode `Canonicalize` on one UTF-16 code unit, which is what `RegExp(escaped, "i")` compares.
//!
//! This is what is left of the M5 pre-filter (`prefilterSearchPack`), retired in S2b: its scanning moved into
//! `whmm-search`, which is the scanner now.

const TEXT_EXTENSIONS: [&str; 12] = [
    ".css",
    ".htm",
    ".html",
    ".js",
    ".json",
    ".lua",
    ".md",
    ".txt",
    ".variantmeshdefinition",
    ".wsmodel",
    ".xml",
    ".xml.material",
];
const LOAD_ORDER_RULES_PATH: &str = "whmm\\load_order.whmm";

/// `name.replace(/\//g, "\\").toLowerCase()`, the key TS uses for classification and `only_names`.
pub fn normalize_name(name: &str) -> String {
    name.replace('/', "\\").to_lowercase()
}

/// Port of `isTextPackedFilePath`; `lower` is already normalized.
pub fn is_text_path(lower: &str) -> bool {
    if lower.starts_with("whmmflows\\") {
        return true;
    }
    // `isLoadOrderRulesPackedFilePath`: trim, slashes, lower case. (JS trim and Rust trim differ on a
    // few exotic characters.)
    if lower.trim() == LOAD_ORDER_RULES_PATH {
        return true;
    }
    let extension = if lower.ends_with(".xml.material") {
        ".xml.material"
    } else {
        match lower.rfind('.') {
            Some(i) => &lower[i..],
            None => return false,
        }
    };
    TEXT_EXTENSIONS.contains(&extension)
}

pub fn is_rigid_path(lower: &str) -> bool {
    lower.ends_with(".rigid_model_v2")
}

/// ECMAScript `Canonicalize(ch)` for non-unicode regular expressions, on one UTF-16 code unit.
pub fn canonicalize_unit(c: u16) -> u16 {
    if (0xD800..=0xDFFF).contains(&c) {
        return c;
    }
    let Some(ch) = char::from_u32(u32::from(c)) else { return c };
    let mut upper = ch.to_uppercase();
    let Some(u) = upper.next() else { return c };
    if upper.next().is_some() || u32::from(u) > 0xFFFF {
        return c;
    }
    let u = u as u16;
    if c >= 128 && u < 128 {
        return c;
    }
    u
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn canonicalize_matches_node_fixture() {
        let fixture = include_str!("canonicalize_js_fixture.txt");
        let mut expected: Vec<u16> = (0..=u16::MAX).collect();
        for line in fixture.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
            let (a, b) = line.split_once(' ').unwrap();
            expected[usize::from(u16::from_str_radix(a, 16).unwrap())] = u16::from_str_radix(b, 16).unwrap();
        }
        // Rust's std Unicode tables and the JS engine's ICU can differ by version. What must hold is
        // that Rust never separates two units JS equates (that would be a false negative): every
        // JS equivalence class maps to one Rust value. Rust may equate more (harmless).
        let mut class_rust: HashMap<u16, u16> = HashMap::new();
        for c in 0..=u16::MAX {
            let rust = canonicalize_unit(c);
            let seen = *class_rust.entry(expected[usize::from(c)]).or_insert(rust);
            assert_eq!(seen, rust, "unit {c:04x} splits a JS equivalence class");
        }
        // Differences must be extra mappings only (JS leaves the unit alone); none are expected for
        // the Unicode version recorded in the fixture header, 4 are known for Rust 1.100 vs Node 24.
        let extra: Vec<u16> = (0..=u16::MAX)
            .filter(|&c| canonicalize_unit(c) != expected[usize::from(c)])
            .collect();
        assert!(extra.iter().all(|&c| expected[usize::from(c)] == c), "Rust changed a unit JS maps: {extra:?}");
        assert!(extra.len() <= 8, "unexpected number of Rust-only mappings: {extra:?}");
    }

    #[test]
    fn canonicalize_known_js_results() {
        // Long s and Kelvin sign stay themselves (they would fold into ASCII).
        assert_eq!(canonicalize_unit(0x17F), 0x17F);
        assert_eq!(canonicalize_unit(0x212A), 0x212A);
        assert_ne!(canonicalize_unit(0x17F), canonicalize_unit(u16::from(b's')));
        assert_ne!(canonicalize_unit(0x212A), canonicalize_unit(u16::from(b'k')));
        // Dotted capital I: toUpperCase("i") is "I", the dotless/dotted ones do not join it.
        assert_eq!(canonicalize_unit(0x130), 0x130);
        assert_eq!(canonicalize_unit(0x131), 0x131);
        assert_eq!(canonicalize_unit(u16::from(b'i')), u16::from(b'I'));
        // sharp s: "SS" is two units.
        assert_eq!(canonicalize_unit(0xDF), 0xDF);
        // micro sign joins Greek capital mu through toUpperCase.
        assert_eq!(canonicalize_unit(0xB5), 0x39C);
        assert_eq!(canonicalize_unit(0x3BC), 0x39C);
        // Greek sigma forms all reach capital sigma.
        assert_eq!(canonicalize_unit(0x3C2), 0x3A3);
        assert_eq!(canonicalize_unit(0x3C3), 0x3A3);
        // Surrogates map to themselves; astral letters are never folded.
        for s in [0xD800u16, 0xD801, 0xDC28, 0xDFFF] {
            assert_eq!(canonicalize_unit(s), s);
        }
        assert_eq!(canonicalize_unit(u16::from(b'a')), u16::from(b'A'));
    }

    #[test]
    fn classification_matches_ts_rules() {
        for (name, text) in [
            ("scripts/campaign/Main.LUA", true),
            ("ui\\x.xml.material", true),
            ("a.xml", true),
            ("whmmflows\\anything", true),
            ("WHMM/load_order.whmm", true),
            ("whmm\\other.whmm", false),
            ("db\\x_tables\\data__", false),
            ("a.dds", false),
            ("noext", false),
            ("x.material", false),
            ("x.variantmeshdefinition", true),
            ("x.wsmodel", true),
            ("x.rigid_model_v2", false),
        ] {
            assert_eq!(is_text_path(&normalize_name(name)), text, "{name}");
        }
        assert!(is_rigid_path(&normalize_name("V/M.RIGID_MODEL_V2")));
    }
}
