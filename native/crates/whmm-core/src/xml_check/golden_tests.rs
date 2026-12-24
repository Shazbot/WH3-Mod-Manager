// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replay of `test/fixtures/xmlCheckNativeGolden.json` and the assertions of `nativeXmlCheck.node.test.ts`. The
//! handwritten corpus is frozen by that test under `test/fixtures/goldenInputs/xmlCheck`; the two sweeps are generated
//! here as it generates them.
use std::fmt::Write;

use super::*;
use crate::json::Json;
use crate::sha256::sha256_hex;

const KINDS: [&str; 4] = ["vmd", "wsmodel", "material", "xml"];

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `JSON.stringify` of a string given as UTF-16: lone surrogates stay escaped.
fn quote(text: &[u16], out: &mut String) {
    out.push('"');
    for c in char::decode_utf16(text.iter().copied()) {
        match c {
            Ok('"') => out.push_str("\\\""),
            Ok('\\') => out.push_str("\\\\"),
            Ok('\u{8}') => out.push_str("\\b"),
            Ok('\t') => out.push_str("\\t"),
            Ok('\n') => out.push_str("\\n"),
            Ok('\u{c}') => out.push_str("\\f"),
            Ok('\r') => out.push_str("\\r"),
            Ok(c) if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            Ok(c) => out.push(c),
            Err(lone) => write!(out, "\\u{:04x}", lone.unpaired_surrogate()).unwrap(),
        }
    }
    out.push('"');
}

/// The JSON text of the addon's result object, which the golden hashes.
fn stringify(result: &FileCheck) -> String {
    let mut out = String::from("{");
    if let Some(values) = &result.values {
        out.push_str("\"values\":[");
        for (i, value) in values.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            quote(value, &mut out);
        }
        out.push(']');
    }
    if let Some(error) = &result.error {
        if result.values.is_some() {
            out.push(',');
        }
        out.push_str("\"error\":{\"code\":");
        quote(&units(error.code), &mut out);
        out.push_str(",\"msg\":");
        quote(&error.msg, &mut out);
        write!(out, ",\"line\":{}", error.line).unwrap();
        if let Some(col) = error.col {
            write!(out, ",\"col\":{col}").unwrap();
        }
        out.push('}');
    }
    out.push('}');
    out
}

fn run(items: &[(&str, Vec<u16>)]) -> Vec<FileCheck> {
    let inputs: Vec<(Kind, &[u16])> = items.iter().map(|(k, t)| (Kind::from_name(k).unwrap(), t.as_slice())).collect();
    check_files(&inputs)
}

fn read(path: &str) -> Json {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/fixtures").join(path);
    Json::parse(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

fn get<'a>(value: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(value, |v, key| v.get(key).unwrap_or_else(|| panic!("no {key}")))
}

fn number(value: &Json) -> usize {
    value.to_json_string().parse().unwrap()
}

/// The `hex` strings of a frozen list as code units.
fn frozen(list: &str) -> Vec<Vec<u16>> {
    let inputs = read("goldenInputs/xmlCheck/inputs.json");
    get(&inputs, &[list])
        .as_arr()
        .unwrap()
        .iter()
        .map(|hex| {
            let hex = hex.as_str().unwrap();
            (0..hex.len()).step_by(4).map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap()).collect()
        })
        .collect()
}

/// The verdicts and the block hashes against the golden's `name` section.
fn assert_golden(name: &str, items: &[(&str, Vec<u16>)]) -> Vec<FileCheck> {
    let golden = read("xmlCheckNativeGolden.json");
    let expected = get(&golden, &[name]);
    let results = run(items);
    assert_eq!(results.len(), number(get(expected, &["items"])), "{name} items");
    let values = results.iter().filter(|r| r.values.is_some()).count();
    let errors = results.iter().filter(|r| r.error.is_some()).count();
    let none = results.iter().filter(|r| r.values.is_none() && r.error.is_none()).count();
    for (key, count) in [("values", values), ("error", errors), ("none", none)] {
        assert_eq!(count, number(get(expected, &["verdicts", key])), "{name} {key} verdicts");
    }
    let size = number(get(expected, &["blockSize"]));
    let hashes = get(expected, &["hashes"]).as_arr().unwrap();
    assert_eq!(results.chunks(size).count(), hashes.len(), "{name} blocks");
    for (block, (chunk, hash)) in results.chunks(size).zip(hashes).enumerate() {
        let json = format!("[{}]", chunk.iter().map(stringify).collect::<Vec<_>>().join(","));
        let first = &items[block * size];
        assert_eq!(
            &sha256_hex(json.as_bytes())[..16],
            hash.as_str().unwrap(),
            "{name} block {block}, first input {} {:?}",
            first.0,
            String::from_utf16_lossy(&first.1[..first.1.len().min(100)])
        );
    }
    results
}

#[test]
fn the_handwritten_corpus_under_every_kind_matches_the_golden() {
    let hand = frozen("hand");
    let golden = read("xmlCheckNativeGolden.json");
    assert_eq!(hand.len(), number(get(&golden, &["hand", "cases"])));
    assert!(hand.len() > 150);
    let items: Vec<(&str, Vec<u16>)> = hand.iter().flat_map(|text| KINDS.iter().map(move |k| (*k, text.clone()))).collect();
    assert_golden("hand", &items);
}

#[test]
fn anchor_cases_prototype_names_and_lone_surrogates() {
    let ws = frozen("samples")[1].clone();
    let mut surrogate_value = units("<a><material>x");
    surrogate_value.push(0xd800);
    surrogate_value.extend(units("y</material></a>"));
    let mut surrogate_name = units("<a");
    surrogate_name.push(0xdc00);
    surrogate_name.extend(units("/>"));
    let results: Vec<String> = run(&[
        ("xml", units("<a>")),
        ("wsmodel", ws),
        ("xml", units("<a></a><b></b>")),
        ("xml", Vec::new()),
        ("xml", units(r#"<a hasOwnProperty="1" b="2"/>"#)),
        ("xml", units(r#"<a hasOwnProperty="1" hasOwnProperty="2"/>"#)),
        ("xml", units(r#"<a __proto__="1" __proto__="2"/>"#)),
        ("wsmodel", units("<m><hasOwnProperty/><material>a.xml.material</material><toString/></m>")),
        ("vmd", units(r#"<v hasOwnProperty="x"><m model="a.rigid" definition="b.def"/></v>"#)),
        ("wsmodel", surrogate_value),
        ("xml", surrogate_name),
    ])
    .iter()
    .map(stringify)
    .collect();
    let message = |i: usize| Json::parse(&results[i]).unwrap().get("error").and_then(|e| e.get("msg")).and_then(Json::as_str).map(str::to_string);
    let unclosed = Json::parse(&results[0]).unwrap();
    assert_eq!(message(0).as_deref(), Some("Unclosed tag 'a'."));
    assert_eq!((number(get(&unclosed, &["error", "line"])), number(get(&unclosed, &["error", "col"]))), (1, 1));
    assert_eq!(results[1], r#"{"values":["variantmeshes/a/g.rigid_model_v2","materials/m1.xml.material","m2.xml.material"]}"#);
    assert_eq!(results[2], "{}");
    assert_eq!(message(3).as_deref(), Some("Start tag expected."));
    assert!(!results[3].contains("\"col\""));
    assert_eq!(results[4], "{}");
    assert_eq!(message(5).as_deref(), Some("Attribute 'hasOwnProperty' is repeated."));
    assert_eq!(message(6).as_deref(), Some("Attribute '__proto__' is repeated."));
    assert_eq!(results[7], r#"{"values":["a.xml.material"]}"#);
    assert_eq!(results[8], r#"{"values":["a.rigid","b.def"]}"#);
    assert_eq!(results[9], r#"{"values":["x\ud800y"]}"#);
    assert!(results[10].contains(r"Tag 'a\udc00' is an invalid name."), "{}", results[10]);
}

#[test]
fn every_bmp_code_unit_in_whitespace_and_name_positions_matches_the_golden() {
    // `$` stands for the code unit
    let templates = [
        ("wsmodel", "<a$b/>"),
        ("wsmodel", "<a><material>$x$</material></a>"),
        ("vmd", "<a$model=\"$v$\" $definition='d'/>"),
        ("xml", "$<a>$</a>$"),
        ("xml", "<a b=$\"1\"$c$=$'2'/>"),
    ];
    let mut items = Vec::with_capacity(0x10000 * templates.len());
    for unit in 0..=0xffffu16 {
        for (kind, template) in templates {
            items.push((kind, units(template).into_iter().map(|u| if u == '$' as u16 { unit } else { u }).collect()));
        }
    }
    assert_golden("bmp", &items);
}

/// `mutateSeed` of the Vitest file (mulberry32).
struct Random(u32);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        f64::from(t ^ (t >> 14)) / 4294967296.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64).floor() as usize
    }
}

fn mutate(text: &[u16], rnd: &mut Random) -> Vec<u16> {
    const SPECIAL: [u16; 18] = [
        b'<' as u16, b'>' as u16, b'&' as u16, b'"' as u16, b'\'' as u16, b'=' as u16, b'/' as u16, b'!' as u16, b'?' as u16,
        b'-' as u16, b'[' as u16, b']' as u16, b';' as u16, b'#' as u16, b' ' as u16, b'\n' as u16, 0xd800, 0xa0,
    ];
    const SNIPPETS: [&str; 12] = ["&amp;", "&lt;", "&#x41;", "<!--", "-->", "<![CDATA[", "]]>", "<?x", "?>", "<!DOCTYPE a [", "]>", "<!ENTITY e \"v\">"];
    let mut out = text.to_vec();
    for _ in 0..1 + rnd.below(3) {
        let at = rnd.below(out.len() + 1);
        match rnd.below(6) {
            0 => {
                let unit = SPECIAL[rnd.below(SPECIAL.len())];
                out.insert(at, unit);
            }
            1 => {
                let end = (at + 1 + rnd.below(3)).min(out.len());
                if at < out.len() {
                    out.drain(at..end);
                }
            }
            2 => out.truncate(at),
            3 => {
                let end = (at + 1 + rnd.below(20)).min(out.len());
                let copy = out[at..end].to_vec();
                out.splice(at..at, copy);
            }
            4 => {
                // the samples are ASCII; the other units added here have no case
                if let Some(unit) = out.get_mut(at) {
                    if let Ok(byte) = u8::try_from(*unit) {
                        if byte.is_ascii_alphabetic() {
                            *unit = u16::from(byte ^ 0x20);
                        }
                    }
                }
            }
            _ => {
                let snippet = units(SNIPPETS[rnd.below(SNIPPETS.len())]);
                out.splice(at..at, snippet);
            }
        }
    }
    out
}

#[test]
fn three_thousand_seeded_mutations_match_the_golden() {
    let samples = frozen("samples");
    let mut rnd = Random(0xc0ffee);
    let items: Vec<(&str, Vec<u16>)> = (0..3000).map(|i| (KINDS[i % 4], mutate(&samples[i % 4], &mut rnd))).collect();
    let results = assert_golden("mutations", &items);
    assert!(results.iter().filter(|r| r.values.is_some()).count() > 100);
    assert!(results.iter().filter(|r| r.error.is_some()).count() > 500);
    assert!(results.iter().filter(|r| r.values.is_none() && r.error.is_none()).count() > 50);
}
