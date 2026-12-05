//! Edit XML File (`executeEditXmlFileNode` in `nodeExecutor.ts`, engine `src/nodeGraph/editXmlFile.ts`): a hand-written
//! XML scanner that keeps exact UTF-16 offsets, a locator over the elements it found, and edits applied as splices of the
//! source text, so everything outside the edit (comments, line endings, quote style, entity spelling) survives.
//!
//! Hazards replicated on purpose (the scanner's first half was never audited, so each is listed here):
//! * every offset (and every offset in an error text) counts UTF-16 code units; a BOM is stripped for scanning and added
//!   back to the offsets afterwards, so error offsets exclude it while element offsets include it;
//! * attributes need no whitespace between them (`a="1"b="2"`), `=` may have whitespace around it, values must be quoted
//!   and may not hold `<`; a duplicate name is an error; entity references are decoded for the value (`&amp;` and the
//!   numeric forms, anything else `&name;` or a lone `&` is an error) but the source spelling is what gets edited;
//! * text outside the document element must be whitespace; `]]>` outside CDATA is an error; `--` inside a comment is an
//!   error; `<?xml` must be the very first thing; `<!DOCTYPE` (upper case only) once, before the root, with a bracket and
//!   quote aware end; any other `<!` is unsupported; a second root is an error as the second start tag is read;
//! * a locator step matches by exact element name (`*` any) and exact decoded attribute values; later steps search the
//!   descendants of the earlier matches, with `ignoreHierarchy` (the default) skipping everything inside `<hierarchy>` and
//!   starting from the `<components>` elements outside it; exactly one final match is required;
//! * `setAttributes` splices values in the source quote style and adds missing attributes before the closing token with
//!   the indentation of the tag; replacements are applied in descending start order (stable); `editAttributes` does a
//!   literal split/join, a global JS regex replace (with `$` patterns) or a formula on the decoded value;
//! * `replaceElement` splices the replacement text over the element and re-parses the whole document;
//! * the file is decoded as lossy UTF-8 (a bad byte becomes U+FFFD, valid in XML) and written back as UTF-8.
use std::collections::HashMap;
use std::sync::Arc;

use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::formula::evaluate_formula;
use crate::js_coerce::{is_trim_char, js_trim, to_number};
use crate::json::Json;
use crate::model::NodeResult;
use crate::nodes::generate::regex_replace_all;
use crate::nodes::get_node_config;
use crate::nodes::packops::pack_priority;
use crate::tables::{has_vanilla_pack_index, pack_index, vanilla_pack_containing, PackedTable, TableEntry};

type Res<T> = Result<T, String>;

const LT: u16 = b'<' as u16;
const GT: u16 = b'>' as u16;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text_of(slice: &[u16]) -> String {
    String::from_utf16_lossy(slice)
}

fn find_units(haystack: &[u16], needle: &str, from: usize) -> Option<usize> {
    let needle = units(needle);
    if from > haystack.len() || needle.len() > haystack.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&at| haystack[at..at + needle.len()] == needle[..])
}

fn starts_with_at(text: &[u16], needle: &str, at: usize) -> bool {
    let needle = units(needle);
    text.len() >= at + needle.len() && text[at..at + needle.len()] == needle[..]
}

fn is_ws(unit: Option<u16>) -> bool {
    matches!(unit, Some(0x20 | 0x09 | 0x0d | 0x0a))
}

fn is_js_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(is_trim_char)
}

fn is_name_start(cp: u32) -> bool {
    cp == 0x3a
        || cp == 0x5f
        || (0x41..=0x5a).contains(&cp)
        || (0x61..=0x7a).contains(&cp)
        || (0xc0..=0xd6).contains(&cp)
        || (0xd8..=0xf6).contains(&cp)
        || (0xf8..=0x2ff).contains(&cp)
        || (0x370..=0x37d).contains(&cp)
        || (0x37f..=0x1fff).contains(&cp)
        || (0x200c..=0x200d).contains(&cp)
        || (0x2070..=0x218f).contains(&cp)
        || (0x2c00..=0x2fef).contains(&cp)
        || (0x3001..=0xd7ff).contains(&cp)
        || (0xf900..=0xfdcf).contains(&cp)
        || (0xfdf0..=0xfffd).contains(&cp)
        || (0x10000..=0xeffff).contains(&cp)
}

fn is_name_char(cp: u32) -> bool {
    is_name_start(cp) || cp == 0x2d || cp == 0x2e || (0x30..=0x39).contains(&cp) || cp == 0xb7 || (0x300..=0x36f).contains(&cp) || (0x203f..=0x2040).contains(&cp)
}

fn is_valid_xml_char(cp: u32) -> bool {
    cp == 0x9 || cp == 0xa || cp == 0xd || (0x20..=0xd7ff).contains(&cp) || (0xe000..=0xfffd).contains(&cp) || (0x10000..=0x10ffff).contains(&cp)
}

/// `codePointAt`: (code point, width in units).
fn code_point_at(text: &[u16], at: usize) -> Option<(u32, usize)> {
    let first = *text.get(at)?;
    if (0xd800..0xdc00).contains(&first) {
        if let Some(&second) = text.get(at + 1) {
            if (0xdc00..0xe000).contains(&second) {
                return Some((0x10000 + ((u32::from(first) - 0xd800) << 10) + (u32::from(second) - 0xdc00), 2));
            }
        }
    }
    Some((u32::from(first), 1))
}

fn ensure_xml_characters(value: &[u16], offset: usize) -> Res<()> {
    let mut at = 0;
    while let Some((cp, width)) = code_point_at(value, at) {
        if !is_valid_xml_char(cp) {
            return Err(format!("Invalid XML character at offset {offset}"));
        }
        at += width;
    }
    Ok(())
}

/// `isValidXmlName`.
pub fn is_valid_xml_name(value: &str) -> bool {
    let all: Vec<u32> = value.chars().map(|ch| ch as u32).collect();
    !all.is_empty() && is_name_start(all[0]) && all[1..].iter().all(|cp| is_name_char(*cp))
}

fn read_name(text: &[u16], at: usize) -> Res<(String, usize)> {
    let Some((first, width)) = code_point_at(text, at).filter(|(cp, _)| is_name_start(*cp)) else {
        return Err(format!("Invalid XML name at offset {at}"));
    };
    let _ = first;
    let mut next = at + width;
    while let Some((cp, width)) = code_point_at(text, next) {
        if !is_name_char(cp) {
            break;
        }
        next += width;
    }
    Ok((text_of(&text[at..next]), next))
}

/// `decodeXmlEntities`.
fn decode_entities(value: &[u16]) -> Res<Vec<u16>> {
    let amp = u16::from(b'&');
    let semicolon = u16::from(b';');
    let mut out: Vec<u16> = Vec::with_capacity(value.len());
    let mut at = 0;
    while at < value.len() {
        if value[at] != amp {
            out.push(value[at]);
            at += 1;
            continue;
        }
        let mut run = at + 1;
        while run < value.len() && value[run] != semicolon && !is_js_space(value[run]) && value[run] != LT {
            run += 1;
        }
        let closed = run > at + 1 && value.get(run) == Some(&semicolon);
        if !closed {
            return Err("Invalid XML entity '&'".to_string());
        }
        let body = text_of(&value[at + 1..run]);
        let entity = text_of(&value[at..=run]);
        let named = match body.as_str() {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => None,
        };
        if let Some(ch) = named {
            out.push(ch as u16);
        } else {
            let number = if let Some(hex) = body.strip_prefix("#x").filter(|hex| !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())) {
                Some(hex.bytes().fold(0.0f64, |total, byte| total * 16.0 + f64::from((byte as char).to_digit(16).unwrap_or(0))))
            } else {
                body.strip_prefix('#')
                    .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
                    .map(|digits| digits.bytes().fold(0.0f64, |total, byte| total * 10.0 + f64::from(byte - b'0')))
            };
            let Some(number) = number else { return Err(format!("Invalid XML entity '{entity}'")) };
            if !number.is_finite() || number.fract() != 0.0 || number > f64::from(u32::MAX) || !is_valid_xml_char(number as u32) {
                return Err(format!("Invalid XML character reference '&{body};'"));
            }
            let ch = char::from_u32(number as u32).ok_or_else(|| format!("Invalid XML character reference '&{body};'"))?;
            let mut buffer = [0u16; 2];
            out.extend_from_slice(ch.encode_utf16(&mut buffer));
        }
        at = run + 1;
    }
    Ok(out)
}

fn find_markup_end(text: &[u16], start: usize, terminator: &str) -> Res<usize> {
    match find_units(text, terminator, start) {
        Some(end) => Ok(end + terminator.len()),
        None => Err(format!("Unclosed XML markup at offset {start}")),
    }
}

fn find_doctype_end(text: &[u16], start: usize) -> Res<usize> {
    let mut quote: Option<u16> = None;
    let mut depth = 0usize;
    for (at, &unit) in text.iter().enumerate().skip(start) {
        if let Some(open) = quote {
            if unit == open {
                quote = None;
            }
            continue;
        }
        if unit == u16::from(b'"') || unit == u16::from(b'\'') {
            quote = Some(unit);
            continue;
        }
        if unit == u16::from(b'[') {
            depth += 1;
            continue;
        }
        if unit == u16::from(b']') && depth > 0 {
            depth -= 1;
            continue;
        }
        if unit == GT && depth == 0 {
            return Ok(at + 1);
        }
    }
    Err(format!("Unclosed doctype at offset {start}"))
}

#[derive(Clone, Debug)]
pub struct Attribute {
    pub name: String,
    pub value: String,
    pub value_start: usize,
    pub value_end: usize,
    pub quote: u16,
}

#[derive(Clone, Debug)]
pub struct Element {
    pub name: String,
    pub start: usize,
    pub start_tag_end: usize,
    pub start_tag_close_start: usize,
    pub end_tag_start: usize,
    pub end: usize,
    pub self_closing: bool,
    pub attributes: Vec<Attribute>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

pub struct Document {
    pub text: Vec<u16>,
    pub root: usize,
    pub elements: Vec<Element>,
}

/// `parseXmlWithOffsets`.
pub fn parse_with_offsets(original: &[u16]) -> Res<Document> {
    let bom = usize::from(original.first() == Some(&0xfeff));
    let text = &original[bom..];
    let mut elements: Vec<Element> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut root: Option<usize> = None;
    let mut saw_document_element = false;
    let mut at = 0;
    let mut xml_declaration_seen = false;
    let mut doctype_seen = false;

    while at < text.len() {
        if text[at] != LT {
            let text_end = text[at..].iter().position(|unit| *unit == LT).map_or(text.len(), |found| at + found);
            let raw = &text[at..text_end];
            if find_units(raw, "]]>", 0).is_some() {
                return Err(format!("CDATA close marker outside CDATA at offset {at}"));
            }
            ensure_xml_characters(raw, at)?;
            decode_entities(raw)?;
            if stack.is_empty() && !raw.iter().all(|unit| is_js_space(*unit)) {
                return Err(format!("Text outside the XML document element at offset {at}"));
            }
            at = text_end;
            continue;
        }
        if starts_with_at(text, "<!--", at) {
            let comment_end = find_markup_end(text, at + 4, "-->")?;
            let body = &text[at + 4..comment_end - 3];
            if find_units(body, "--", 0).is_some() {
                return Err(format!("Invalid '--' in XML comment at offset {at}"));
            }
            at = comment_end;
            continue;
        }
        if starts_with_at(text, "<![CDATA[", at) {
            if stack.is_empty() {
                return Err(format!("CDATA is only allowed inside an XML element at offset {at}"));
            }
            let Some(cdata_end) = find_units(text, "]]>", at + 9) else { return Err(format!("Unclosed CDATA at offset {at}")) };
            ensure_xml_characters(&text[at + 9..cdata_end], at + 9)?;
            at = cdata_end + 3;
            continue;
        }
        if starts_with_at(text, "<?", at) {
            let pi_end = find_markup_end(text, at + 2, "?>")?;
            let target_start = at + 2;
            let (target, _) = read_name(text, target_start)?;
            if lower(&target) == "xml" {
                if xml_declaration_seen || saw_document_element || target_start != 2 {
                    return Err("XML declaration must be the first processing instruction".into());
                }
                xml_declaration_seen = true;
            }
            at = pi_end;
            continue;
        }
        if starts_with_at(text, "<!DOCTYPE", at) {
            if doctype_seen || saw_document_element || !stack.is_empty() {
                return Err("DOCTYPE must appear once before the document element".into());
            }
            doctype_seen = true;
            at = find_doctype_end(text, at + 9)?;
            continue;
        }
        if starts_with_at(text, "<!", at) {
            return Err(format!("Unsupported XML declaration at offset {at}"));
        }
        if starts_with_at(text, "</", at) {
            let name_start = at + 2;
            let mut name_at = name_start;
            while is_ws(text.get(name_at).copied()) {
                name_at += 1;
            }
            if name_at != name_start {
                return Err(format!("Whitespace is not allowed after '</' at offset {at}"));
            }
            let (name, next) = read_name(text, name_at)?;
            let mut close_at = next;
            while is_ws(text.get(close_at).copied()) {
                close_at += 1;
            }
            if text.get(close_at) != Some(&GT) {
                return Err(format!("Expected '>' for closing element at offset {at}"));
            }
            let Some(index) = stack.pop().filter(|index| elements[*index].name == name) else {
                return Err(format!("Mismatched closing element '{name}' at offset {at}"));
            };
            elements[index].end_tag_start = at;
            elements[index].end = close_at + 1;
            at = close_at + 1;
            continue;
        }

        let start = at;
        let (name, name_end) = read_name(text, at + 1)?;
        let mut attributes: Vec<Attribute> = Vec::new();
        let mut next = name_end;
        let mut self_closing = false;
        let mut close_index: Option<usize> = None;
        while next < text.len() {
            while is_ws(text.get(next).copied()) {
                next += 1;
            }
            if text.get(next) == Some(&GT) {
                close_index = Some(next);
                break;
            }
            if text.get(next) == Some(&u16::from(b'/')) && text.get(next + 1) == Some(&GT) {
                self_closing = true;
                close_index = Some(next + 1);
                break;
            }
            if text.get(next) == Some(&u16::from(b'/')) {
                return Err(format!("Expected '>' after '/' at offset {next}"));
            }
            let attribute_start = next;
            let (attribute_name, after) = read_name(text, next)?;
            next = after;
            if attributes.iter().any(|existing| existing.name == attribute_name) {
                return Err(format!("Duplicate XML attribute '{attribute_name}' at offset {attribute_start}"));
            }
            while is_ws(text.get(next).copied()) {
                next += 1;
            }
            if text.get(next) != Some(&u16::from(b'=')) {
                return Err(format!("Expected '=' after XML attribute '{attribute_name}'"));
            }
            next += 1;
            while is_ws(text.get(next).copied()) {
                next += 1;
            }
            let value_start = next;
            let quote = text.get(next).copied().filter(|unit| *unit == u16::from(b'"') || *unit == u16::from(b'\''));
            let Some(quote) = quote else { return Err(format!("XML attribute value must be quoted at offset {next}")) };
            let inner_start = next + 1;
            let mut scan = inner_start;
            while scan < text.len() && text[scan] != quote {
                if text[scan] == LT {
                    return Err("The '<' character is not allowed in an XML attribute value".into());
                }
                scan += 1;
            }
            if scan >= text.len() {
                return Err(format!("Unclosed XML attribute value at offset {next}"));
            }
            let raw = &text[inner_start..scan];
            ensure_xml_characters(raw, inner_start)?;
            let decoded = decode_entities(raw)?;
            next = scan + 1;
            attributes.push(Attribute { name: attribute_name, value: text_of(&decoded), value_start: value_start + 1, value_end: next - 1, quote });
        }
        let Some(close_index) = close_index else { return Err(format!("Unclosed start element '{name}' at offset {start}")) };
        let close_start = close_index - usize::from(self_closing);
        let element = Element {
            name,
            start,
            start_tag_end: close_index + 1,
            start_tag_close_start: close_start,
            end_tag_start: close_start,
            end: if self_closing { close_index + 1 } else { usize::MAX },
            self_closing,
            attributes,
            parent: stack.last().copied(),
            children: Vec::new(),
        };
        let index = elements.len();
        if let Some(&parent) = stack.last() {
            elements[parent].children.push(index);
        } else {
            if root.is_some() {
                return Err("Multiple XML document elements".into());
            }
            root = Some(index);
            saw_document_element = true;
        }
        let closing = !element.self_closing;
        elements.push(element);
        if closing {
            stack.push(index);
        }
        at = close_index + 1;
    }
    if let Some(&open) = stack.last() {
        return Err(format!("Unclosed XML element '{}'", elements[open].name));
    }
    let Some(root) = root else { return Err("XML document has no root element".into()) };
    if bom > 0 {
        for element in &mut elements {
            element.start += bom;
            element.start_tag_end += bom;
            element.start_tag_close_start += bom;
            element.end_tag_start += bom;
            element.end += bom;
            for attribute in &mut element.attributes {
                attribute.value_start += bom;
                attribute.value_end += bom;
            }
        }
    }
    Ok(Document { text: original.to_vec(), root, elements })
}

fn has_hierarchy_ancestor(doc: &Document, index: usize) -> bool {
    let mut ancestor = doc.elements[index].parent;
    while let Some(current) = ancestor {
        if doc.elements[current].name == "hierarchy" {
            return true;
        }
        ancestor = doc.elements[current].parent;
    }
    false
}

fn descendants_of(doc: &Document, index: usize) -> Vec<usize> {
    let mut out = Vec::new();
    fn visit(doc: &Document, index: usize, out: &mut Vec<usize>) {
        out.push(index);
        for &child in &doc.elements[index].children {
            visit(doc, child, out);
        }
    }
    for &child in &doc.elements[index].children {
        visit(doc, child, &mut out);
    }
    out
}

fn collect_unique(items: Vec<usize>) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    items.into_iter().filter(|item| seen.insert(*item)).collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Configuration (JavaScript `typeof` and truthiness over the JSON the node got)

fn str_field<'a>(value: &'a Json, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Json::as_str)
}

fn truthy(value: &Json, key: &str) -> bool {
    value.get(key).is_some_and(Json::is_truthy)
}

/// `step.attributes || []` iterated: arrays are the normal case, a string iterates its characters, anything else throws.
fn iterate_attributes(step: &Json) -> Res<Vec<Json>> {
    match step.get("attributes") {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::Arr(items)) => Ok(items.clone()),
        Some(Json::Str(text)) => Ok(text.chars().map(|ch| Json::Str(ch.to_string())).collect()),
        Some(Json::Bool(false)) => Ok(Vec::new()),
        Some(Json::Num(number)) if *number == 0.0 || number.is_nan() => Ok(Vec::new()),
        Some(Json::Num(number)) => Err(format!("number {} is not iterable (cannot read property Symbol(Symbol.iterator))", Json::Num(*number).to_js_string())),
        Some(Json::Bool(true)) => Err("boolean true is not iterable (cannot read property Symbol(Symbol.iterator))".into()),
        Some(Json::Obj(_)) => Err("object is not iterable (cannot read property Symbol(Symbol.iterator))".into()),
    }
}

fn validate_locator(steps: &[Json]) -> Res<Option<String>> {
    if steps.is_empty() {
        return Ok(Some("XML locator requires at least one step".into()));
    }
    for (index, step) in steps.iter().enumerate() {
        let number = index + 1;
        let Some(element_name) = str_field(step, "elementName").filter(|_| step.is_truthy()) else {
            return Ok(Some(format!("Invalid XML locator step {number}")));
        };
        let trimmed = js_trim(element_name);
        if trimmed != "*" && !is_valid_xml_name(trimmed) {
            return Ok(Some(format!("Invalid XML element name '{element_name}' in locator step {number}")));
        }
        let mut names: Vec<String> = Vec::new();
        for attribute in iterate_attributes(step)? {
            let name = str_field(&attribute, "name").filter(|name| attribute.is_truthy() && !js_trim(name).is_empty());
            let Some(name) = name else { return Ok(Some(format!("Incomplete XML locator attribute in step {number}"))) };
            let trimmed = js_trim(name).to_string();
            if !is_valid_xml_name(&trimmed) {
                return Ok(Some(format!("Invalid XML attribute name '{name}' in locator step {number}")));
            }
            if names.contains(&trimmed) {
                return Ok(Some(format!("Duplicate XML locator attribute '{trimmed}' in step {number}")));
            }
            names.push(trimmed.clone());
            if !str_field(&attribute, "value").is_some_and(|value| !js_trim(value).is_empty()) {
                return Ok(Some(format!("Incomplete XML locator attribute '{trimmed}' in step {number}")));
            }
        }
    }
    Ok(None)
}

fn validate_action(action: &str, edits: &[Json], replacement: &str) -> Option<String> {
    match action {
        "setAttributes" => {
            if edits.is_empty() {
                return Some("Set attributes requires at least one attribute edit".into());
            }
            let mut names: Vec<String> = Vec::new();
            for edit in edits {
                let name = str_field(edit, "name").filter(|name| edit.is_truthy() && !js_trim(name).is_empty());
                let value_ok = str_field(edit, "newValue").is_some_and(|value| !js_trim(value).is_empty());
                let (Some(name), true) = (name, value_ok) else { return Some("Incomplete XML attribute edit".into()) };
                let trimmed = js_trim(name).to_string();
                if !is_valid_xml_name(&trimmed) {
                    return Some(format!("Invalid XML mutation attribute name '{name}'"));
                }
                if names.contains(&trimmed) {
                    return Some(format!("Duplicate XML mutation attribute '{trimmed}'"));
                }
                names.push(trimmed);
            }
            None
        }
        "editAttributes" => {
            if edits.is_empty() {
                return Some("Edit attributes requires at least one attribute edit".into());
            }
            let mut names: Vec<String> = Vec::new();
            let mut has_complete = false;
            for edit in edits {
                let (Some(raw_name), Some(new_value)) = (str_field(edit, "name"), str_field(edit, "newValue")) else {
                    return Some("Incomplete XML attribute edit".into());
                };
                if !edit.is_truthy() {
                    return Some("Incomplete XML attribute edit".into());
                }
                let name = js_trim(raw_name);
                let operation = edit.get("operation").filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_else(|| "replace".into());
                let match_text = str_field(edit, "match").unwrap_or("");
                let input = if operation == "formula" { new_value } else { match_text };
                // `Boolean(name || match || edit.newValue)`: `match` here is the string form.
                if name.is_empty() && match_text.is_empty() && new_value.is_empty() {
                    continue;
                }
                if name.is_empty() || js_trim(input).is_empty() {
                    return Some("Incomplete XML attribute edit".into());
                }
                if !is_valid_xml_name(name) {
                    return Some(format!("Invalid XML mutation attribute name '{raw_name}'"));
                }
                if names.iter().any(|existing| existing == name) {
                    return Some(format!("Duplicate XML mutation attribute '{name}'"));
                }
                names.push(name.to_string());
                if operation == "regexReplace" {
                    if let Err(message) = compile_check(match_text) {
                        return Some(format!("Invalid XML attribute regular expression '{match_text}': Invalid regular expression: /{match_text}/g: {message}"));
                    }
                } else if operation != "replace" && operation != "formula" {
                    return Some(format!("Invalid XML attribute edit operation '{}'", edit.get("operation").map(Json::to_js_string).unwrap_or_else(|| "undefined".into())));
                }
                has_complete = true;
            }
            if has_complete {
                None
            } else {
                Some("Edit attributes requires at least one complete attribute edit".into())
            }
        }
        "replaceElement" => {
            if js_trim(replacement).is_empty() {
                Some("Replacement XML is required".into())
            } else {
                None
            }
        }
        _ => Some("Invalid XML action".into()),
    }
}

fn compile_check(pattern: &str) -> Result<(), String> {
    let pattern_units: Vec<u32> = pattern.encode_utf16().map(u32::from).collect();
    regress::Regex::from_unicode(pattern_units.into_iter(), regress::Flags::default()).map(|_| ()).map_err(|error| error.text)
}

// ---------------------------------------------------------------------------------------------------------------
// Edits

fn escape_attribute_value(value: &str, quote: u16) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' if quote == u16::from(b'"') => out.push_str("&quot;"),
            '\'' if quote == u16::from(b'\'') => out.push_str("&apos;"),
            '\r' => out.push_str("&#xD;"),
            '\n' => out.push_str("&#xA;"),
            '\t' => out.push_str("&#x9;"),
            other => out.push(other),
        }
    }
    out
}

/// `text.lastIndexOf(unit, from)` with a negative `from` taken as 0.
fn last_index_of(text: &[u16], unit: u16, from: i64) -> i64 {
    if text.is_empty() {
        return -1;
    }
    let start = from.max(0).min(text.len() as i64 - 1);
    let mut at = start;
    while at >= 0 {
        if text[at as usize] == unit {
            return at;
        }
        at -= 1;
    }
    -1
}

fn line_indent_at(text: &[u16], offset: usize) -> Vec<u16> {
    let from = offset as i64 - 1;
    let line_start = (last_index_of(text, 0x0a, from).max(last_index_of(text, 0x0d, from)) + 1) as usize;
    let prefix: &[u16] = if line_start >= offset { &[] } else { &text[line_start..offset] };
    prefix.iter().copied().take_while(|unit| *unit == 0x20 || *unit == 0x09).collect()
}

struct Replacement {
    start: usize,
    end: usize,
    value: Vec<u16>,
}

fn apply_replacements(text: &[u16], mut replacements: Vec<Replacement>) -> Vec<u16> {
    replacements.sort_by_key(|replacement| std::cmp::Reverse(replacement.start));
    let mut edited = text.to_vec();
    for replacement in replacements {
        let mut next: Vec<u16> = edited[..replacement.start.min(edited.len())].to_vec();
        next.extend_from_slice(&replacement.value);
        next.extend_from_slice(&edited[replacement.end.min(edited.len())..]);
        edited = next;
    }
    edited
}

fn contains_newline(slice: &[u16]) -> bool {
    slice.iter().any(|unit| *unit == 0x0a || *unit == 0x0d)
}

fn apply_set_attributes(text: &[u16], element: &Element, edits: &[Json]) -> Vec<u16> {
    let mut replacements: Vec<Replacement> = Vec::new();
    let mut missing: Vec<(String, String)> = Vec::new();
    for edit in edits {
        let name = js_trim(str_field(edit, "name").unwrap_or("")).to_string();
        let new_value = str_field(edit, "newValue").unwrap_or("").to_string();
        match element.attributes.iter().find(|attribute| attribute.name == name) {
            Some(existing) => replacements.push(Replacement { start: existing.value_start, end: existing.value_end, value: units(&escape_attribute_value(&new_value, existing.quote)) }),
            None => missing.push((name, new_value)),
        }
    }
    if !missing.is_empty() {
        let (at, value) = addition_for_missing(text, element, &missing);
        replacements.push(Replacement { start: at, end: at, value });
    }
    apply_replacements(text, replacements)
}

fn addition_for_missing(text: &[u16], element: &Element, missing: &[(String, String)]) -> (usize, Vec<u16>) {
    let close_at = element.start_tag_close_start;
    let mut trailing_start = close_at;
    while trailing_start > element.start && is_ws(text.get(trailing_start - 1).copied()) {
        trailing_start -= 1;
    }
    let trailing = &text[trailing_start..close_at];
    let opening = &text[element.start..element.start_tag_end];
    let multiline = contains_newline(opening);
    let quote = element.attributes.first().map_or(u16::from(b'"'), |attribute| attribute.quote);
    let quote_text = text_of(&[quote]);
    let rendered = |name: &str, value: &str| format!("{name}={quote_text}{}{quote_text}", escape_attribute_value(value, quote));
    if contains_newline(trailing) || multiline {
        let first_multiline = element.attributes.iter().find(|attribute| {
            let name_start = attribute.value_start as i64 - attribute.name.encode_utf16().count() as i64 - 2;
            let name_start = name_start.max(0) as usize;
            contains_newline(&text[element.start..name_start.max(element.start).min(text.len())])
        });
        let indent: Vec<u16> = match first_multiline {
            Some(attribute) => line_indent_at(text, (attribute.value_start as i64 - attribute.name.encode_utf16().count() as i64 - 2).max(0) as usize),
            None => {
                let mut indent = line_indent_at(text, element.start);
                indent.extend_from_slice(&units("  "));
                indent
            }
        };
        let has_crlf = |slice: &[u16]| slice.windows(2).any(|pair| pair == [0x0d, 0x0a]);
        let newline: &str = if has_crlf(opening) || has_crlf(trailing) {
            "\r\n"
        } else if opening.contains(&0x0d) || trailing.contains(&0x0d) {
            "\r"
        } else {
            "\n"
        };
        let mut value: Vec<u16> = Vec::new();
        for (name, new_value) in missing {
            value.extend(units(newline));
            value.extend_from_slice(&indent);
            value.extend(units(&rendered(name, new_value)));
        }
        return (if trailing.is_empty() { close_at } else { trailing_start }, value);
    }
    let joined = missing.iter().map(|(name, value)| rendered(name, value)).collect::<Vec<_>>().join(" ");
    (trailing_start, units(&format!(" {joined}")))
}

fn apply_edit_attributes(text: &[u16], element: &Element, edits: &[Json]) -> Res<Result<Vec<u16>, String>> {
    let mut replacements: Vec<Replacement> = Vec::new();
    for edit in edits {
        let raw_name = str_field(edit, "name").unwrap_or("");
        let new_value = str_field(edit, "newValue").unwrap_or("");
        if js_trim(raw_name).is_empty() && !truthy(edit, "match") && new_value.is_empty() {
            continue;
        }
        let name = js_trim(raw_name);
        let Some(existing) = element.attributes.iter().find(|attribute| attribute.name == name) else {
            return Ok(Err(format!("XML attribute '{name}' was not found on the matched element")));
        };
        let operation = edit.get("operation").filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_else(|| "replace".into());
        let match_text = str_field(edit, "match").unwrap_or("");
        let next_value: String = match operation.as_str() {
            "replace" => existing.value.split(match_text).collect::<Vec<_>>().join(new_value),
            "regexReplace" => match regex_replace_all(match_text, &existing.value, new_value) {
                Some(value) => value,
                None => return Ok(Err(format!("Could not edit XML attribute '{name}': Invalid regular expression: /{match_text}/g: Invalid pattern"))),
            },
            "formula" => {
                let original = to_number(Some(&Json::Str(existing.value.clone())));
                if !original.is_finite() {
                    return Ok(Err(format!("XML attribute '{name}' must contain a finite number for formula edits")));
                }
                match evaluate_formula(new_value, original) {
                    Ok(result) => Json::Num(result).to_js_string(),
                    Err(message) => return Ok(Err(format!("Could not edit XML attribute '{name}': {message}"))),
                }
            }
            other => return Ok(Err(format!("Invalid XML attribute edit operation '{}'", if edit.get("operation").is_some() { other } else { "undefined" }))),
        };
        replacements.push(Replacement { start: existing.value_start, end: existing.value_end, value: units(&escape_attribute_value(&next_value, existing.quote)) });
    }
    Ok(Ok(apply_replacements(text, replacements)))
}

pub struct EditResult {
    pub text: Vec<u16>,
}

/// `applyEditXmlFile`: `Ok(Err(text))` is a failed edit, `Err` a throw.
pub fn apply_edit(source: &[u16], config: &Json) -> Res<Result<EditResult, String>> {
    let action = str_field(config, "action").unwrap_or("");
    let steps = config.get("locatorSteps").and_then(Json::as_arr);
    let edits = config.get("attributeEdits").and_then(Json::as_arr);
    let replacement = str_field(config, "replacementXml");
    let ignore_hierarchy = match config.get("ignoreHierarchy") {
        Some(Json::Bool(flag)) => Some(*flag),
        _ => None,
    };
    let (Some(ignore_hierarchy), Some(steps), Some(edits), Some(replacement)) = (ignore_hierarchy, steps, edits, replacement) else {
        return Ok(Err("Invalid XML node configuration".into()));
    };
    if !["setAttributes", "editAttributes", "replaceElement"].contains(&action) {
        return Ok(Err("Invalid XML node configuration".into()));
    }
    if let Some(message) = validate_locator(steps)? {
        return Ok(Err(message));
    }
    if let Some(message) = validate_action(action, edits, replacement) {
        return Ok(Err(message));
    }
    let document = match parse_with_offsets(source) {
        Ok(document) => document,
        Err(message) => return Ok(Err(message)),
    };
    let scopes: Vec<usize> = if ignore_hierarchy {
        let components: Vec<usize> = (0..document.elements.len()).filter(|index| document.elements[*index].name == "components" && !has_hierarchy_ancestor(&document, *index)).collect();
        if components.is_empty() {
            return Ok(Err("XML document has no <components> element".into()));
        }
        components
    } else {
        vec![document.root]
    };
    let initial: Vec<usize> = if ignore_hierarchy {
        scopes.iter().flat_map(|scope| descendants_of(&document, *scope)).collect()
    } else {
        std::iter::once(document.root).chain(descendants_of(&document, document.root)).collect()
    };
    let mut candidates = collect_unique(initial.into_iter().filter(|index| !ignore_hierarchy || !has_hierarchy_ancestor(&document, *index)).collect());
    for (step_index, step) in steps.iter().enumerate() {
        let element_name = js_trim(str_field(step, "elementName").unwrap_or("")).to_string();
        let step_attributes = iterate_attributes(step)?;
        candidates = collect_unique(
            candidates
                .into_iter()
                .filter(|index| {
                    let element = &document.elements[*index];
                    if element_name != "*" && element.name != element_name {
                        return false;
                    }
                    step_attributes.iter().all(|attribute| {
                        let wanted = js_trim(str_field(attribute, "name").unwrap_or(""));
                        element.attributes.iter().find(|existing| existing.name == wanted).is_some_and(|candidate| Some(candidate.value.as_str()) == str_field(attribute, "value"))
                    })
                })
                .collect(),
        );
        if candidates.is_empty() {
            return Ok(Err(format!("XML locator step {} matched no elements", step_index + 1)));
        }
        if step_index < steps.len() - 1 {
            candidates = collect_unique(
                candidates.iter().flat_map(|scope| descendants_of(&document, *scope)).filter(|index| !ignore_hierarchy || !has_hierarchy_ancestor(&document, *index)).collect(),
            );
        }
    }
    if candidates.len() != 1 {
        return Ok(Err(format!("XML locator final step matched {} elements; expected exactly one", candidates.len())));
    }
    let target = &document.elements[candidates[0]];
    let edited: Vec<u16> = match action {
        "setAttributes" => apply_set_attributes(&document.text, target, edits),
        "editAttributes" => match apply_edit_attributes(&document.text, target, edits)? {
            Ok(text) => text,
            Err(message) => return Ok(Err(message)),
        },
        _ => {
            let replacement_units = units(replacement);
            if let Err(message) = parse_with_offsets(&replacement_units) {
                return Ok(Err(message));
            }
            let mut edited: Vec<u16> = document.text[..target.start].to_vec();
            edited.extend_from_slice(&replacement_units);
            edited.extend_from_slice(&document.text[target.end..]);
            if let Err(message) = parse_with_offsets(&edited) {
                return Ok(Err(format!("Replacement XML would make the document invalid: {message}")));
            }
            edited
        }
    };
    Ok(Ok(EditResult { text: edited }))
}

// ---------------------------------------------------------------------------------------------------------------
// The node

/// `normalizeXmlFilePath`.
pub(crate) fn normalize_xml_file_path(path: &str) -> String {
    let mut out = String::new();
    let mut in_separator = false;
    for ch in path.chars() {
        if ch == '\\' || ch == '/' {
            if !in_separator {
                out.push('\\');
            }
            in_separator = true;
        } else {
            in_separator = false;
            out.push(ch);
        }
    }
    lower(&out)
}

fn file_name_of_pack(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn failure(message: impl Into<String>) -> Res<NodeResult<FlowData>> {
    Ok(NodeResult::failure(message))
}

/// A file read from a pack with its decompressed bytes, as TypeScript's `readPack(..., {filesToRead})` hands it back.
fn packed_file_entry(pack_path: &str, index: &crate::tables::PackIndexEntry, name: &str) -> Option<PackedTable> {
    let file = index.files.iter().find(|file| file.name == name)?;
    let bytes = index.payload_of(name).ok()?;
    let _ = pack_path;
    Some(PackedTable {
        name: file.name.clone(),
        file_size: file.file_size,
        start_pos: file.start_pos,
        is_compressed: file.is_compressed,
        guid: None,
        version: None,
        db_preamble: None,
        read_only: false,
        parse_error: None,
        table_schema: None,
        rows: None,
        tail: Vec::new(),
        hand_built: false,
        payload: None,
        raw: Some(Arc::new(bytes)),
        entry_count: None,
    })
}

/// The source files of the result: `inputData.sourceFiles` or `inputData.files`.
fn edit_table(entry: &Arc<TableEntry>, config: &Json, source_files: &[Json]) -> Res<NodeResult<FlowData>> {
    let file_name = entry.output.as_ref().and_then(|output| output.file_name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| entry.name.clone());
    let Some(buffer) = entry.table.raw.as_ref() else { return failure(format!("XML file '{file_name}' has no readable content")) };
    let source_text = String::from_utf8_lossy(buffer).into_owned();
    let source_units = units(&source_text);
    let result = match apply_edit(&source_units, config)? {
        Ok(result) => result,
        Err(message) => return failure(message),
    };
    let selection = |tables: Vec<Arc<TableEntry>>| NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: source_files.to_vec() }))));
    if result.text == source_units {
        return Ok(selection(vec![Arc::clone(entry)]));
    }
    let edited = text_of(&result.text).into_bytes();
    let mut table = entry.table.with_rows(None);
    table.file_size = edited.len() as u32;
    table.raw = Some(Arc::new(edited));
    let output = crate::tables::EntryOutput {
        file_name: Some(file_name),
        replaces_source_pack_path: entry.output.as_ref().and_then(|output| output.replaces_source_pack_path.clone()),
        output_path_prefix: entry.output.as_ref().and_then(|output| output.output_path_prefix.clone()),
        output_path_suffix: entry.output.as_ref().and_then(|output| output.output_path_suffix.clone()),
    };
    Ok(selection(vec![Arc::new(TableEntry {
        name: entry.name.clone(),
        file_name: entry.file_name.clone(),
        source_name: entry.source_name.clone(),
        source_path: entry.source_path.clone(),
        table: Arc::new(table),
        adjusted: entry.adjusted.clone(),
        output: Some(output),
    })]))
}

/// `executeEditXmlFileNode`.
pub fn edit_xml_file(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Res<NodeResult<FlowData>> {
    let input = call.input.one().cloned();
    let (is_tables, tables_input, pack_files) = match &input {
        Some(FlowData::Tables(selection)) => (true, Some(Arc::clone(selection)), Vec::new()),
        Some(FlowData::Json(json)) if json.get("type").and_then(Json::as_str) == Some("PackFiles") => {
            (false, None, json.get("files").and_then(Json::as_arr).cloned().unwrap_or_default())
        }
        _ => return failure("Invalid input: Expected PackFiles or TableSelection data"),
    };
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else { return failure("Invalid XML node configuration") };
    let target_mode = str_field(&parsed, "targetMode");
    if target_mode != Some("path") && target_mode != Some("input") {
        return failure("Invalid XML file target mode");
    }
    let target_mode = target_mode.unwrap_or("path").to_string();
    let (Some(file_path), Some(Json::Bool(_))) = (str_field(&parsed, "filePath"), parsed.get("ignoreHierarchy")) else {
        return failure("Invalid XML node configuration");
    };
    if !matches!(parsed.get("locatorSteps"), Some(Json::Arr(_))) || !matches!(parsed.get("attributeEdits"), Some(Json::Arr(_))) {
        return failure("Invalid XML node configuration");
    }
    if !["setAttributes", "editAttributes", "replaceElement"].contains(&str_field(&parsed, "action").unwrap_or("")) {
        return failure("Invalid XML action");
    }
    if str_field(&parsed, "replacementXml").is_none() {
        return failure("Invalid XML replacement configuration");
    }
    if target_mode == "path" && js_trim(file_path).is_empty() {
        return failure("XML file path is required");
    }
    if target_mode == "input" && !is_tables {
        return failure("Previous output requires a TableSelection input");
    }
    if !is_tables && target_mode != "path" {
        return failure("PackFiles input requires an exact XML file path");
    }
    let file_path = file_path.to_string();
    let requested = normalize_xml_file_path(&file_path);
    // `xmlConfig`: only the five fields the engine reads.
    let config = {
        let mut object = crate::json::JsonObject::new();
        for key in ["ignoreHierarchy", "locatorSteps", "action", "attributeEdits", "replacementXml"] {
            if let Some(value) = parsed.get(key) {
                object.insert(key, value.clone());
            }
        }
        Json::Obj(object)
    };

    if let Some(selection) = tables_input {
        let tables = &selection.tables;
        let path_of = |entry: &TableEntry| entry.output.as_ref().and_then(|output| output.file_name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| entry.name.clone());
        let selected: Vec<&Arc<TableEntry>> = if target_mode == "input" { tables.iter().collect() } else { tables.iter().filter(|entry| normalize_xml_file_path(&path_of(entry)) == requested).collect() };
        if selected.len() != 1 {
            return failure(if target_mode == "input" {
                format!("Previous output must contain exactly one XML file (found {})", selected.len())
            } else {
                format!("XML path must match exactly one previous-output file (found {})", selected.len())
            });
        }
        return edit_table(selected[0], &config, &selection.source_files);
    }

    let loaded: Vec<&Json> = pack_files.iter().filter(|file| file.get("loaded").is_some_and(Json::is_truthy)).collect();
    if loaded.is_empty() {
        return failure("PackFiles input contains no loaded packs");
    }
    let ranks = pack_priority(ctx);
    let vanilla_names = ctx.env.app_data.all_vanilla_pack_names.clone();
    let name_of = |file: &Json| file.get("name").and_then(Json::as_str).unwrap_or("").to_string();
    let path_of = |file: &Json| file.get("path").and_then(Json::as_str).unwrap_or("").to_string();
    let vanilla_files: Vec<&Json> = loaded.iter().copied().filter(|file| vanilla_names.contains(&name_of(file))).collect();
    let vanilla_index = !vanilla_files.is_empty() && has_vanilla_pack_index(ctx);

    let mut targeted: Vec<(String, String)> = Vec::new();
    let mut original_names: HashMap<String, String> = HashMap::new();
    let mut add_candidate = |pack_path: &str, file_name: &str, targeted: &mut Vec<(String, String)>| {
        match original_names.get(pack_path) {
            None => {
                original_names.insert(pack_path.to_string(), file_name.to_string());
            }
            Some(original) if normalize_xml_file_path(original) != requested => return,
            Some(_) => {}
        }
        targeted.push((pack_path.to_string(), requested.clone()));
    };
    if vanilla_index {
        if let Some(pack_name) = vanilla_pack_containing(ctx, &requested) {
            let found = vanilla_files.iter().find(|file| lower(&name_of(file)) == lower(&pack_name) || lower(file_name_of_pack(&path_of(file))) == lower(&pack_name));
            if let Some(file) = found {
                add_candidate(&path_of(file), &requested, &mut targeted);
            }
        }
    }
    for file in &loaded {
        if vanilla_index && vanilla_names.contains(&name_of(file)) {
            continue;
        }
        let path = path_of(file);
        let Ok(index) = pack_index(ctx, &path) else { continue };
        if let Some(found) = index.files.iter().find(|entry| normalize_xml_file_path(&entry.name) == requested) {
            add_candidate(&path, &found.name, &mut targeted);
        }
    }
    // `resolveFileSourcePacks`: the highest rank wins, the first listed pack on a tie.
    let mut winner: Option<(i64, String)> = None;
    for (pack_path, _) in &targeted {
        let rank = ranks.get(pack_path).map_or(-1, |rank| *rank as i64);
        if winner.as_ref().is_some_and(|(current, _)| *current >= rank) {
            continue;
        }
        winner = Some((rank, pack_path.clone()));
    }
    let Some((_, winning_path)) = winner else { return failure(format!("No loaded pack contains XML file '{file_path}'")) };

    let requested_name = original_names.get(&winning_path).cloned().unwrap_or_else(|| requested.clone());
    let index = match pack_index(ctx, &winning_path) {
        Ok(index) => index,
        Err(message) => return failure(message),
    };
    let found = index.files.iter().find(|entry| normalize_xml_file_path(&entry.name) == requested && entry.name == requested_name).map(|entry| entry.name.clone());
    let packed = found.and_then(|name| packed_file_entry(&winning_path, &index, &name));
    let Some(packed) = packed else { return failure(format!("XML file '{file_path}' could not be read from its winning pack")) };
    let source_file = loaded.iter().find(|file| path_of(file) == winning_path);
    let file_name = packed.name.clone();
    let entry = Arc::new(TableEntry {
        name: file_name.clone(),
        file_name: file_name.clone(),
        source_name: source_file.map(|file| name_of(file)).filter(|name| !name.is_empty()).unwrap_or_else(|| index.name.clone()),
        source_path: source_file.map(|file| path_of(file)).filter(|path| !path.is_empty()).unwrap_or_else(|| winning_path.clone()),
        table: Arc::new(packed),
        adjusted: None,
        output: Some(crate::tables::EntryOutput { file_name: Some(file_name), ..Default::default() }),
    });
    edit_table(&entry, &config, &pack_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Res<Document> {
        parse_with_offsets(&units(text))
    }

    #[test]
    fn offsets_count_utf16_units_and_a_bom_shifts_elements_not_errors() {
        let document = parse("\u{feff}<a x=\"😀\"><b/></a>").unwrap();
        let a = &document.elements[document.root];
        assert_eq!((a.start, a.start_tag_end, a.end_tag_start, a.end), (1, 11, 15, 19));
        assert_eq!((a.attributes[0].value_start, a.attributes[0].value_end), (7, 9));
        assert_eq!(parse("\u{feff}<a></b>").err().unwrap(), "Mismatched closing element 'b' at offset 3");
    }

    #[test]
    fn entities_and_the_scanner_refusals() {
        assert_eq!(text_of(&decode_entities(&units("a&amp;&#65;&#x42;&lt;")).unwrap()), "a&AB<");
        for (text, message) in [
            ("&foo;", "Invalid XML entity '&foo;'"),
            ("&#X41;", "Invalid XML entity '&#X41;'"),
            ("a & b", "Invalid XML entity '&'"),
            ("&#0;", "Invalid XML character reference '&#0;'"),
            ("&#xD800;", "Invalid XML character reference '&#xD800;'"),
        ] {
            assert_eq!(decode_entities(&units(text)).err().unwrap(), message, "{text}");
        }
        assert_eq!(parse("<a b=\"1\" b=\"2\"/>").err().unwrap(), "Duplicate XML attribute 'b' at offset 9");
        assert_eq!(parse("<a/><b/>").err().unwrap(), "Multiple XML document elements");
        assert_eq!(parse("<a b='1'c='2'/>").unwrap().elements[0].attributes.len(), 2);
        assert!(is_valid_xml_name("é:a-b.1") && !is_valid_xml_name("1a") && !is_valid_xml_name(""));
    }

    #[test]
    fn added_attributes_follow_the_layout_of_the_tag() {
        let config = |edits: &str| Json::parse(&format!(r#"{{"ignoreHierarchy":false,"locatorSteps":[{{"elementName":"a","attributes":[]}}],"action":"setAttributes","attributeEdits":{edits},"replacementXml":""}}"#)).unwrap();
        let run = |xml: &str, edits: &str| text_of(&apply_edit(&units(xml), &config(edits)).unwrap().ok().unwrap().text);
        let edits = r#"[{"name":"n","newValue":"v"}]"#;
        assert_eq!(run("<a x=\"1\"/>", edits), "<a x=\"1\" n=\"v\"/>");
        assert_eq!(run("<a x=\"1\"\r\n   y=\"2\"\r\n/>", edits), "<a x=\"1\"\r\n   y=\"2\"\r\n   n=\"v\"\r\n/>");
        assert_eq!(run("<a x='1'  />", r#"[{"name":"n","newValue":"it's"}]"#), "<a x='1' n='it&apos;s'  />");
    }
}
