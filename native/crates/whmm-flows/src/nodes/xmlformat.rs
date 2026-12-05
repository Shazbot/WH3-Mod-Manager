//! The XML formatters of Edit Text File (`textFileFormatting.ts`): `prettyXml`, `compactXml` and `autoIndent`, on a port of
//! fast-xml-parser 4.5 (`XMLValidator.validate`, `XMLParser` with `preserveOrder` and `processEntities: false`,
//! `XMLBuilder`), with the number and boolean conversions of its `parseTagValue` (strnum 1.1), `DocTypeReader`, and the
//! quirks that follow from them:
//!
//! * text that looks like a number or a boolean is converted and printed back (`1.50` is `1.5`, `0x1F` is `31`);
//! * attributes without a value, DOCTYPE declarations and the data of processing instructions are dropped;
//! * CDATA sections become plain text; attribute values are trimmed; `\r\n` and `\r` are read as `\n`;
//! * more than 100 nested elements is an error.
//!
//! Errors carry fast-xml-parser's own messages (they are part of the warning text).
use whmm_core::js::number_to_string;

use crate::js_coerce::is_trim_char;

type Res<T> = Result<T, String>;

fn u(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn s(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn is_js_space(c: u16) -> bool {
    char::from_u32(c as u32).is_some_and(is_trim_char)
}

fn trim(units: &[u16]) -> &[u16] {
    let start = units.iter().position(|c| !is_js_space(*c)).unwrap_or(units.len());
    let end = units.iter().rposition(|c| !is_js_space(*c)).map_or(start, |at| at + 1);
    &units[start..end]
}

fn find(haystack: &[u16], needle: &str, from: usize) -> Option<usize> {
    let needle = u(needle);
    if from > haystack.len() || needle.len() > haystack.len() - from {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|at| haystack[*at..*at + needle.len()] == needle[..])
}

fn starts_at(data: &[u16], at: usize, text: &str) -> bool {
    let needle = u(text);
    data.len() >= at && data.len() - at >= needle.len() && data[at..at + needle.len()] == needle[..]
}

/// `data[i]` as a code unit or -1.
fn c(data: &[u16], i: isize) -> i32 {
    if i < 0 {
        return -1;
    }
    data.get(i as usize).map_or(-1, |c| *c as i32)
}

// ---------------------------------------------------------------------------------------------------------------
// util.isName

fn is_name_start(c: u16) -> bool {
    matches!(c, 0x3a | 0x41..=0x5a | 0x5f | 0x61..=0x7a | 0xc0..=0xd6 | 0xd8..=0xf6 | 0xf8..=0x2ff | 0x370..=0x37d | 0x37f..=0x1fff | 0x200c..=0x200d | 0x2070..=0x218f | 0x2c00..=0x2fef | 0x3001..=0xd7ff | 0xf900..=0xfdcf | 0xfdf0..=0xfffd)
}

fn is_name_char(c: u16) -> bool {
    is_name_start(c) || matches!(c, 0x2d | 0x2e | 0x30..=0x39 | 0xb7 | 0x300..=0x36f | 0x203f..=0x2040)
}

fn is_name(name: &[u16]) -> bool {
    !name.is_empty() && is_name_start(name[0]) && name[1..].iter().all(|c| is_name_char(*c))
}

// ---------------------------------------------------------------------------------------------------------------
// XMLValidator.validate (allowBooleanAttributes: true)

#[derive(Debug)]
struct ValidationError {
    message: String,
    line: usize,
    col: Option<usize>,
}

fn line_col(data: &[u16], index: usize) -> (usize, usize) {
    let head = &data[..index.min(data.len())];
    let mut line = 1;
    let mut last_start = 0;
    for (at, unit) in head.iter().enumerate() {
        if *unit == 10 {
            line += 1;
            last_start = at + 1;
        }
    }
    (line, head.len() - last_start + 1)
}

fn err_at(data: &[u16], message: impl Into<String>, index: usize) -> ValidationError {
    let (line, col) = line_col(data, index);
    ValidationError { message: message.into(), line, col: Some(col) }
}

fn is_white_space(c: i32) -> bool {
    matches!(c, 32 | 9 | 10 | 13)
}

fn read_pi(data: &[u16], mut i: usize) -> Result<usize, ValidationError> {
    let start = i;
    while i < data.len() {
        if data[i] == b'?' as u16 || data[i] == b' ' as u16 {
            let name = &data[start..i];
            if i > 5 && name == u("xml").as_slice() {
                return Err(err_at(data, "XML declaration allowed only at the start of the document.", i));
            } else if data[i] == b'?' as u16 && c(data, i as isize + 1) == b'>' as i32 {
                i += 1;
                break;
            }
        }
        i += 1;
    }
    Ok(i)
}

fn read_comment_and_cdata(data: &[u16], mut i: usize) -> usize {
    let len = data.len();
    if len > i + 5 && c(data, i as isize + 1) == 45 && c(data, i as isize + 2) == 45 {
        i += 3;
        while i < len {
            if data[i] == 45 && c(data, i as isize + 1) == 45 && c(data, i as isize + 2) == 62 {
                i += 2;
                break;
            }
            i += 1;
        }
    } else if len > i + 8 && starts_at(data, i + 1, "DOCTYPE") {
        let mut angle = 1;
        i += 8;
        while i < len {
            if data[i] == 60 {
                angle += 1;
            } else if data[i] == 62 {
                angle -= 1;
                if angle == 0 {
                    break;
                }
            }
            i += 1;
        }
    } else if len > i + 9 && starts_at(data, i + 1, "[CDATA[") {
        i += 8;
        while i < len {
            if data[i] == 93 && c(data, i as isize + 1) == 93 && c(data, i as isize + 2) == 62 {
                i += 2;
                break;
            }
            i += 1;
        }
    }
    i
}

struct AttrStr {
    value: Vec<u16>,
    index: usize,
    tag_closed: bool,
}

fn read_attribute_str(data: &[u16], mut i: usize) -> Option<AttrStr> {
    let mut value = Vec::new();
    let mut start_char = 0u16;
    let mut tag_closed = false;
    while i < data.len() {
        let unit = data[i];
        if unit == 34 || unit == 39 {
            if start_char == 0 {
                start_char = unit;
            } else if start_char == unit {
                start_char = 0;
            }
        } else if unit == 62 && start_char == 0 {
            tag_closed = true;
            break;
        }
        value.push(unit);
        i += 1;
    }
    if start_char != 0 {
        return None;
    }
    Some(AttrStr { value, index: i, tag_closed })
}

struct AttrMatch {
    start: usize,
    ws_len: usize,
    name: Vec<u16>,
    g3: bool,
    g4: bool,
    end: usize,
}

/// `getAllMatches(attrStr, /(\s*)([^\s=]+)(\s*=)?(\s*(['"])(([\s\S])*?)\5)?/g)`.
fn validator_attr_matches(text: &[u16]) -> Vec<AttrMatch> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let mut found = None;
        for q in from..text.len() {
            let mut p = q;
            while p < text.len() && is_js_space(text[p]) {
                p += 1;
            }
            if p < text.len() && !is_js_space(text[p]) && text[p] != 61 {
                found = Some((q, p));
                break;
            }
        }
        let Some((q, name_start)) = found else { break };
        let mut p = name_start;
        while p < text.len() && !is_js_space(text[p]) && text[p] != 61 {
            p += 1;
        }
        let name = text[name_start..p].to_vec();
        let mut after = p;
        let mut g3 = false;
        let mut look = p;
        while look < text.len() && is_js_space(text[look]) {
            look += 1;
        }
        if look < text.len() && text[look] == 61 {
            g3 = true;
            after = look + 1;
        }
        let mut g4 = false;
        let mut look = after;
        while look < text.len() && is_js_space(text[look]) {
            look += 1;
        }
        if look < text.len() && (text[look] == 34 || text[look] == 39) {
            let quote = text[look];
            if let Some(close) = text[look + 1..].iter().position(|unit| *unit == quote) {
                g4 = true;
                after = look + 1 + close + 1;
            }
        }
        out.push(AttrMatch { start: q, ws_len: name_start - q, name, g3, g4, end: after });
        from = after;
    }
    out
}

/// `validateAttributeString`: `Err((message, position))` with the position of the offending match.
fn validate_attribute_string(attr: &[u16]) -> Result<(), (String, usize)> {
    let mut seen: Vec<Vec<u16>> = Vec::new();
    for m in validator_attr_matches(attr) {
        let name = s(&m.name);
        let position = m.start + m.ws_len;
        if m.ws_len == 0 {
            return Err((format!("Attribute '{name}' has no space in starting."), position));
        } else if m.g3 && !m.g4 {
            return Err((format!("Attribute '{name}' is without value."), position));
        }
        if !is_name(&m.name) {
            return Err((format!("Attribute '{name}' is an invalid name."), position));
        }
        if seen.contains(&m.name) {
            return Err((format!("Attribute '{name}' is repeated."), position));
        }
        seen.push(m.name);
        let _ = m.end;
    }
    Ok(())
}

fn validate_number_ampersand(data: &[u16], mut i: usize) -> i64 {
    let mut hex = false;
    if c(data, i as isize) == b'x' as i32 {
        i += 1;
        hex = true;
    }
    while i < data.len() {
        let unit = data[i];
        if unit == 59 {
            return i as i64;
        }
        let ok = matches!(unit, 0x30..=0x39) || (hex && matches!(unit, 0x41..=0x46 | 0x61..=0x66));
        if !ok {
            break;
        }
        i += 1;
    }
    -1
}

fn validate_ampersand(data: &[u16], i: usize) -> i64 {
    let mut i = i + 1;
    if c(data, i as isize) == 59 {
        return -1;
    }
    if c(data, i as isize) == 35 {
        return validate_number_ampersand(data, i + 1);
    }
    let mut count = 0;
    while i < data.len() {
        let unit = data[i];
        if (matches!(unit, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 95)) && count < 20 {
            i += 1;
            count += 1;
            continue;
        }
        if unit == 59 {
            break;
        }
        return -1;
    }
    i as i64
}

/// `XMLValidator.validate(text, { allowBooleanAttributes: true })`.
fn validate(input: &[u16]) -> Result<(), ValidationError> {
    let data: &[u16] = if input.first() == Some(&0xfeff) { &input[1..] } else { input };
    let len = data.len();
    let mut tags: Vec<(Vec<u16>, usize)> = Vec::new();
    let mut tag_found = false;
    let mut reached_root = false;
    let mut i = 0usize;
    while i < len {
        if data[i] == 60 && c(data, i as isize + 1) == 63 {
            i = read_pi(data, i + 2)?;
        } else if data[i] == 60 {
            let tag_start = i;
            i += 1;
            if c(data, i as isize) == 33 {
                i = read_comment_and_cdata(data, i);
                i += 1;
                continue;
            }
            let mut closing = false;
            if c(data, i as isize) == 47 {
                closing = true;
                i += 1;
            }
            let mut tag_name: Vec<u16> = Vec::new();
            while i < len && !matches!(data[i], 62 | 32 | 9 | 10 | 13) {
                tag_name.push(data[i]);
                i += 1;
            }
            let mut tag_name = trim(&tag_name).to_vec();
            if tag_name.last() == Some(&47) {
                tag_name.pop();
                i -= 1;
            }
            if !is_name(&tag_name) {
                let message = if trim(&tag_name).is_empty() { "Invalid space after '<'.".to_string() } else { format!("Tag '{}' is an invalid name.", s(&tag_name)) };
                return Err(err_at(data, message, i));
            }
            let Some(result) = read_attribute_str(data, i) else {
                return Err(err_at(data, format!("Attributes for '{}' have open quote.", s(&tag_name)), i));
            };
            let mut attr = result.value;
            i = result.index;
            if attr.last() == Some(&47) {
                let attr_start = i - attr.len();
                attr.pop();
                if let Err((message, position)) = validate_attribute_string(&attr) {
                    return Err(err_at(data, message, attr_start + position));
                }
                tag_found = true;
            } else if closing {
                if !result.tag_closed {
                    return Err(err_at(data, format!("Closing tag '{}' doesn't have proper closing.", s(&tag_name)), i));
                } else if !trim(&attr).is_empty() {
                    return Err(err_at(data, format!("Closing tag '{}' can't have attributes or invalid starting.", s(&tag_name)), tag_start));
                } else if tags.is_empty() {
                    return Err(err_at(data, format!("Closing tag '{}' has not been opened.", s(&tag_name)), tag_start));
                } else {
                    let (open_name, open_pos) = tags.pop().unwrap();
                    if tag_name != open_name {
                        let (line, col) = line_col(data, open_pos);
                        return Err(err_at(
                            data,
                            format!("Expected closing tag '{}' (opened in line {line}, col {col}) instead of closing tag '{}'.", s(&open_name), s(&tag_name)),
                            tag_start,
                        ));
                    }
                    if tags.is_empty() {
                        reached_root = true;
                    }
                }
            } else {
                if let Err((message, position)) = validate_attribute_string(&attr) {
                    return Err(err_at(data, message, (i + position).saturating_sub(attr.len())));
                }
                if reached_root {
                    return Err(err_at(data, "Multiple possible root nodes found.", i));
                }
                tags.push((tag_name.clone(), tag_start));
                tag_found = true;
            }
            i += 1;
            while i < len {
                if data[i] == 60 {
                    if c(data, i as isize + 1) == 33 {
                        i = read_comment_and_cdata(data, i + 1);
                        i += 1;
                        continue;
                    } else if c(data, i as isize + 1) == 63 {
                        i = read_pi(data, i + 1)?;
                    } else {
                        break;
                    }
                } else if data[i] == 38 {
                    let after = validate_ampersand(data, i);
                    if after == -1 {
                        return Err(err_at(data, "char '&' is not expected.", i));
                    }
                    i = after as usize;
                } else if reached_root && !is_white_space(data[i] as i32) {
                    return Err(err_at(data, "Extra text at the end", i));
                }
                i += 1;
            }
            if c(data, i as isize) == 60 {
                // `i--` then the loop's `i++`: the `<` is read again.
                continue;
            }
        } else if is_white_space(data[i] as i32) {
        } else {
            return Err(err_at(data, format!("char '{}' is not expected.", s(&data[i..i + 1])), i));
        }
        i += 1;
    }
    if !tag_found {
        return Err(ValidationError { message: "Start tag expected.".to_string(), line: 1, col: None });
    } else if tags.len() == 1 {
        return Err(err_at(data, format!("Unclosed tag '{}'.", s(&tags[0].0)), tags[0].1));
    } else if !tags.is_empty() {
        let names: Vec<String> = tags.iter().map(|(name, _)| format!("    \"{}\"", s(name))).collect();
        return Err(ValidationError { message: format!("Invalid '[{}\n]' found.", names.join(",\n")).replace('\n', ""), line: 1, col: Some(1) });
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// strnum

#[derive(Clone, Debug, PartialEq)]
enum TextValue {
    Str(String),
    Num(f64),
    Bool(bool),
}

impl TextValue {
    fn to_js_string(&self) -> String {
        match self {
            TextValue::Str(text) => text.clone(),
            TextValue::Num(number) => number_to_string(*number),
            TextValue::Bool(flag) => flag.to_string(),
        }
    }
}

fn js_number(text: &str) -> f64 {
    crate::js_coerce::string_to_number(text)
}

fn trim_zeros(num: &str) -> String {
    if num.contains('.') {
        let mut out = num.trim_end_matches('0').to_string();
        if out == "." {
            out = "0".to_string();
        } else if out.starts_with('.') {
            out = format!("0{out}");
        } else if out.ends_with('.') {
            out.pop();
        }
        return out;
    }
    num.to_string()
}

/// `toNumber(str, { hex: true, leadingZeros: true, eNotation: true })`.
fn to_number(text: &str) -> TextValue {
    if text.is_empty() {
        return TextValue::Str(String::new());
    }
    let trimmed = crate::js_coerce::js_trim(text);
    if text == "0" {
        return TextValue::Num(0.0);
    }
    let bytes = trimmed.as_bytes();
    let (sign, unsigned) = match bytes.first() {
        Some(b'-') | Some(b'+') => (Some(bytes[0] as char), &trimmed[1..]),
        _ => (None, trimmed),
    };
    if (unsigned.starts_with("0x") && unsigned.len() > 2 && unsigned[2..].chars().all(|ch| ch.is_ascii_hexdigit())) && !unsigned.is_empty() {
        let mut value = 0f64;
        for digit in unsigned[2..].chars() {
            value = value * 16.0 + digit.to_digit(16).unwrap() as f64;
        }
        return TextValue::Num(if sign == Some('-') { -value } else { value });
    }
    if trimmed.contains(['e', 'E']) {
        // /^([-\+])?(0*)([0-9]*(\.[0-9]*)?[eE][-\+]?[0-9]+)$/
        let rest = unsigned.trim_start_matches('0');
        let valid = {
            let mut chars = rest.char_indices().peekable();
            let mut seen_dot = false;
            let mut index = 0;
            while let Some((at, ch)) = chars.peek().copied() {
                if ch.is_ascii_digit() {
                    chars.next();
                } else if ch == '.' && !seen_dot {
                    seen_dot = true;
                    chars.next();
                } else {
                    index = at;
                    break;
                }
                index = at + 1;
            }
            let tail = &rest[index..];
            let mut tail_chars = tail.chars();
            matches!(tail_chars.next(), Some('e') | Some('E')) && {
                let exponent: String = tail_chars.collect();
                let digits = exponent.strip_prefix(['-', '+']).unwrap_or(&exponent);
                !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
            }
        };
        if valid {
            let number: String = format!("{}{}", sign.map(String::from).unwrap_or_default(), rest);
            return TextValue::Num(js_number(&number));
        }
        return TextValue::Str(text.to_string());
    }
    // /^([\-\+])?(0*)([0-9]*(\.[0-9]*)?)$/
    let body = unsigned;
    let (int_part, frac_part) = match body.find('.') {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    if !int_part.chars().all(|ch| ch.is_ascii_digit()) || frac_part.is_some_and(|frac| !frac.chars().all(|ch| ch.is_ascii_digit())) {
        return TextValue::Str(text.to_string());
    }
    let zeros = body.len() - body.trim_start_matches('0').len();
    let leading_zeros = &body[..zeros];
    let remainder = &body[zeros..];
    let trimmed_zeros = trim_zeros(remainder);
    if leading_zeros == text {
        return TextValue::Num(0.0);
    }
    let number = js_number(trimmed);
    let number_text = number_to_string(number);
    if number_text.contains(['e', 'E']) {
        return TextValue::Num(number);
    }
    let sign_text = sign.map(String::from).unwrap_or_else(|| "undefined".to_string());
    if trimmed.contains('.') {
        if (number_text == "0" && trimmed_zeros.is_empty()) || number_text == trimmed_zeros || (sign.is_some() && number_text == format!("-{trimmed_zeros}")) {
            return TextValue::Num(number);
        }
        return TextValue::Str(text.to_string());
    }
    if !leading_zeros.is_empty() {
        return if trimmed_zeros == number_text || format!("{sign_text}{trimmed_zeros}") == number_text { TextValue::Num(number) } else { TextValue::Str(text.to_string()) };
    }
    if trimmed == number_text || trimmed == format!("{sign_text}{number_text}") {
        TextValue::Num(number)
    } else {
        TextValue::Str(text.to_string())
    }
}

fn parse_value(value: &str) -> TextValue {
    let trimmed = crate::js_coerce::js_trim(value);
    if trimmed == "true" {
        TextValue::Bool(true)
    } else if trimmed == "false" {
        TextValue::Bool(false)
    } else {
        to_number(value)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// XMLParser (preserveOrder)

#[derive(Clone, Debug)]
enum ONode {
    Text(TextValue),
    Comment(String),
    Pi { name: String, attrs: Vec<(String, String)> },
    Element { name: String, children: Vec<ONode>, attrs: Vec<(String, String)> },
}

/// An element still open: name, children so far, attributes.
type OpenElement = (String, Vec<ONode>, Vec<(String, String)>);

struct Parser {
    /// The open elements below the document, outermost first; the document's children are in `root`.
    stack: Vec<OpenElement>,
    root: Vec<ONode>,
}

impl Parser {
    fn children_mut(&mut self) -> &mut Vec<ONode> {
        match self.stack.last_mut() {
            Some(open) => &mut open.1,
            None => &mut self.root,
        }
    }

    /// `saveTextToParentTag`.
    fn save_text(&mut self, text: &mut Vec<u16>) {
        if !text.is_empty() {
            if let Some(value) = parse_text_data(&s(text), false) {
                self.children_mut().push(ONode::Text(value));
            }
        }
        text.clear();
    }
}

/// `parseTextData`: trim (unless `dont_trim`), then `parseValue`; `None` for empty text.
fn parse_text_data(text: &str, dont_trim: bool) -> Option<TextValue> {
    let value = if dont_trim { text } else { crate::js_coerce::js_trim(text) };
    if value.is_empty() {
        return None;
    }
    Some(parse_value(value))
}

/// `attrsRegx`-driven `buildAttributesMap`.
fn build_attributes(attr: &[u16]) -> Vec<(String, String)> {
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut from = 0;
    while from < attr.len() {
        let Some(start) = (from..attr.len()).find(|at| !is_js_space(attr[*at]) && attr[*at] != 61) else { break };
        let mut p = start;
        while p < attr.len() && !is_js_space(attr[p]) && attr[p] != 61 {
            p += 1;
        }
        let name = s(&attr[start..p]);
        while p < attr.len() && is_js_space(attr[p]) {
            p += 1;
        }
        let mut end = p;
        let mut value: Option<String> = None;
        if p < attr.len() && attr[p] == 61 {
            let mut look = p + 1;
            while look < attr.len() && is_js_space(attr[look]) {
                look += 1;
            }
            if look < attr.len() && (attr[look] == 34 || attr[look] == 39) {
                let quote = attr[look];
                if let Some(close) = attr[look + 1..].iter().position(|unit| *unit == quote) {
                    value = Some(s(&attr[look + 1..look + 1 + close]));
                    end = look + 1 + close + 1;
                }
            }
        }
        from = end;
        if let Some(value) = value {
            let value = crate::js_coerce::js_trim(&value).to_string();
            match attrs.iter_mut().find(|(key, _)| *key == name) {
                Some(slot) => slot.1 = value,
                None => attrs.push((name, value)),
            }
        }
    }
    attrs
}

struct TagExp {
    tag_name: Vec<u16>,
    tag_exp: Vec<u16>,
    close_index: usize,
}

/// `readTagExp(xmlData, i, false, closing)`: `None` when the tag is not closed.
fn read_tag_exp(data: &[u16], i: usize, closing: &[u16]) -> Option<TagExp> {
    let mut boundary = 0u16;
    let mut exp: Vec<u16> = Vec::new();
    let mut close_index = None;
    let mut index = i + 1;
    while index < data.len() {
        let mut ch = data[index];
        if boundary != 0 {
            if ch == boundary {
                boundary = 0;
            }
        } else if ch == 34 || ch == 39 {
            boundary = ch;
        } else if ch == closing[0] {
            if closing.len() > 1 {
                if data.get(index + 1) == Some(&closing[1]) {
                    close_index = Some(index);
                    break;
                }
            } else {
                close_index = Some(index);
                break;
            }
        } else if ch == 9 {
            ch = 32;
        }
        exp.push(ch);
        index += 1;
    }
    let close_index = close_index?;
    let separator = exp.iter().position(|unit| is_js_space(*unit));
    let (tag_name, tag_exp) = match separator {
        Some(at) => {
            let rest = &exp[at + 1..];
            let start = rest.iter().position(|unit| !is_js_space(*unit)).unwrap_or(rest.len());
            (exp[..at].to_vec(), rest[start..].to_vec())
        }
        None => (exp.clone(), exp),
    };
    Some(TagExp { tag_name, tag_exp, close_index })
}

fn find_closing_index(data: &[u16], needle: &str, from: usize, message: &str) -> Res<usize> {
    match find(data, needle, from) {
        Some(at) => Ok(at + needle.encode_utf16().count() - 1),
        None => Err(message.to_string()),
    }
}

fn skip_whitespace(data: &[u16], mut i: usize) -> usize {
    while i < data.len() && is_js_space(data[i]) {
        i += 1;
    }
    i
}

fn has_seq(data: &[u16], seq: &str, i: usize) -> bool {
    seq.encode_utf16().enumerate().all(|(j, unit)| data.get(i + j + 1) == Some(&unit))
}

fn validate_entity_name(name: &[u16]) -> Res<()> {
    if is_name(name) {
        Ok(())
    } else {
        Err(format!("Invalid entity name {}", s(name)))
    }
}

fn read_identifier_val(data: &[u16], mut i: usize, kind: &str) -> Res<usize> {
    let start = data.get(i).copied();
    if start != Some(34) && start != Some(39) {
        return Err(format!("Expected quoted string, found \"{}\"", start.map_or("undefined".to_string(), |unit| s(&[unit]))));
    }
    let quote = start.unwrap();
    i += 1;
    while i < data.len() && data[i] != quote {
        i += 1;
    }
    if data.get(i) != Some(&quote) {
        return Err(format!("Unterminated {kind} value"));
    }
    Ok(i + 1)
}

fn read_entity_exp(data: &[u16], i: usize) -> Res<(Vec<u16>, usize)> {
    let mut i = skip_whitespace(data, i);
    let mut name = Vec::new();
    while i < data.len() && !is_js_space(data[i]) && data[i] != 34 && data[i] != 39 {
        name.push(data[i]);
        i += 1;
    }
    validate_entity_name(&name)?;
    i = skip_whitespace(data, i);
    let head: Vec<u16> = data[i.min(data.len())..(i + 6).min(data.len())].to_vec();
    if s(&head).to_uppercase() == "SYSTEM" {
        return Err("External entities are not supported".to_string());
    } else if data.get(i) == Some(&37) {
        return Err("Parameter entities are not supported".to_string());
    }
    i = read_identifier_val(data, i, "entity")?;
    Ok((name, i - 1))
}

fn read_notation_exp(data: &[u16], i: usize) -> Res<usize> {
    let mut i = skip_whitespace(data, i);
    let mut name = Vec::new();
    while i < data.len() && !is_js_space(data[i]) {
        name.push(data[i]);
        i += 1;
    }
    validate_entity_name(&name)?;
    i = skip_whitespace(data, i);
    let kind = s(&data[i.min(data.len())..(i + 6).min(data.len())]).to_uppercase();
    if kind != "SYSTEM" && kind != "PUBLIC" {
        return Err(format!("Expected SYSTEM or PUBLIC, found \"{kind}\""));
    }
    i += kind.encode_utf16().count();
    i = skip_whitespace(data, i);
    if kind == "PUBLIC" {
        i = read_identifier_val(data, i, "publicIdentifier")?;
        i = skip_whitespace(data, i);
        if data.get(i) == Some(&34) || data.get(i) == Some(&39) {
            i = read_identifier_val(data, i, "systemIdentifier")?;
        }
    } else {
        let before = i;
        i = read_identifier_val(data, i, "systemIdentifier")?;
        if i == before + 2 {
            return Err("Missing mandatory system identifier for SYSTEM notation".to_string());
        }
    }
    Ok(i - 1)
}

fn read_element_exp(data: &[u16], i: usize) -> Res<usize> {
    let mut i = skip_whitespace(data, i);
    let mut name = Vec::new();
    while i < data.len() && !is_js_space(data[i]) {
        name.push(data[i]);
        i += 1;
    }
    if !is_name(&name) {
        return Err(format!("Invalid element name: \"{}\"", s(&name)));
    }
    i = skip_whitespace(data, i);
    if data.get(i) == Some(&69) && has_seq(data, "MPTY", i) {
        i += 4;
    } else if data.get(i) == Some(&65) && has_seq(data, "NY", i) {
        i += 2;
    } else if data.get(i) == Some(&40) {
        i += 1;
        while i < data.len() && data[i] != 41 {
            i += 1;
        }
        if data.get(i) != Some(&41) {
            return Err("Unterminated content model".to_string());
        }
    } else {
        return Err(format!("Invalid Element Expression, found \"{}\"", data.get(i).map_or("undefined".to_string(), |unit| s(&[*unit]))));
    }
    Ok(i)
}

/// `DocTypeReader.readDocType` (entities are read for their errors only; `processEntities` is off).
fn read_doc_type(data: &[u16], mut i: usize) -> Res<usize> {
    if !starts_at(data, i + 3, "OCTYPE") {
        return Err("Invalid Tag instead of DOCTYPE".to_string());
    }
    i += 9;
    let mut angle = 1;
    let mut has_body = false;
    let mut comment = false;
    while i < data.len() {
        if data[i] == 60 && !comment {
            if has_body && has_seq(data, "!ENTITY", i) {
                i += 7;
                let (_, next) = read_entity_exp(data, i + 1)?;
                i = next;
            } else if has_body && has_seq(data, "!ELEMENT", i) {
                i += 8;
                i = read_element_exp(data, i + 1)?;
            } else if has_body && has_seq(data, "!ATTLIST", i) {
                i += 8;
            } else if has_body && has_seq(data, "!NOTATION", i) {
                i += 9;
                i = read_notation_exp(data, i + 1)?;
            } else if has_seq(data, "!--", i) {
                comment = true;
            } else {
                return Err("Invalid DOCTYPE".to_string());
            }
            angle += 1;
        } else if data[i] == 62 {
            if comment {
                if i >= 2 && data[i - 1] == 45 && data[i - 2] == 45 {
                    comment = false;
                    angle -= 1;
                }
            } else {
                angle -= 1;
            }
            if angle == 0 {
                break;
            }
        } else if data[i] == 91 {
            has_body = true;
        }
        i += 1;
    }
    if angle != 0 {
        return Err("Unclosed DOCTYPE".to_string());
    }
    Ok(i)
}

const MAX_NESTED_TAGS: usize = 100;

/// `parseXml`: the ordered tree of the document.
fn parse_xml(input: &[u16]) -> Res<Vec<ONode>> {
    // `xmlData.replace(/\r\n?/g, "\n")`
    let mut data: Vec<u16> = Vec::with_capacity(input.len());
    let mut k = 0;
    while k < input.len() {
        if input[k] == 13 {
            data.push(10);
            if input.get(k + 1) == Some(&10) {
                k += 1;
            }
        } else {
            data.push(input[k]);
        }
        k += 1;
    }
    let mut parser = Parser { stack: Vec::new(), root: Vec::new() };
    let mut text: Vec<u16> = Vec::new();
    let mut i = 0usize;
    while i < data.len() {
        let ch = data[i];
        if ch != 60 {
            text.push(ch);
            i += 1;
            continue;
        }
        let next = c(&data, i as isize + 1);
        if next == 47 {
            let close = find_closing_index(&data, ">", i, "Closing Tag is not closed.")?;
            parser.save_text(&mut text);
            // `currentNode = tagsNodeStack.pop()`
            if let Some((name, children, attrs)) = parser.stack.pop() {
                parser.children_mut().push(ONode::Element { name, children, attrs });
            }
            i = close;
        } else if next == 63 {
            let Some(tag) = read_tag_exp(&data, i, &u("?>")) else { return Err("Pi Tag is not closed.".to_string()) };
            parser.save_text(&mut text);
            let name = s(&tag.tag_name);
            let attrs = if tag.tag_name != tag.tag_exp { build_attributes(&tag.tag_exp) } else { Vec::new() };
            parser.children_mut().push(ONode::Pi { name, attrs });
            i = tag.close_index + 1;
        } else if starts_at(&data, i + 1, "!--") {
            let end = find_closing_index(&data, "-->", i + 4, "Comment is not closed.")?;
            let comment = s(&data[(i + 4).min(data.len())..end.saturating_sub(2).max((i + 4).min(data.len()))]);
            parser.save_text(&mut text);
            parser.children_mut().push(ONode::Comment(comment));
            i = end;
        } else if starts_at(&data, i + 1, "!D") {
            i = read_doc_type(&data, i)?;
        } else if starts_at(&data, i + 1, "![") {
            let close = find_closing_index(&data, "]]>", i, "CDATA is not closed.")? as isize - 2;
            let exp = if close as usize >= i + 9 { s(&data[i + 9..close as usize]) } else { String::new() };
            parser.save_text(&mut text);
            let value = parse_text_data(&exp, true).unwrap_or(TextValue::Str(String::new()));
            parser.children_mut().push(ONode::Text(value));
            i = (close + 2) as usize;
        } else {
            let Some(tag) = read_tag_exp(&data, i, &u(">")) else { return Err("Cannot read properties of undefined (reading 'tagName')".to_string()) };
            let mut tag_name = tag.tag_name.clone();
            let mut tag_exp = tag.tag_exp.clone();
            if !text.is_empty() && !parser.stack.is_empty() {
                parser.save_text(&mut text);
            }
            if !tag_exp.is_empty() && tag_exp.last() == Some(&47) {
                if tag_name.last() == Some(&47) {
                    tag_name.pop();
                    tag_exp = tag_name.clone();
                } else {
                    tag_exp.pop();
                }
                let attrs = if tag_name != tag_exp { build_attributes(&tag_exp) } else { Vec::new() };
                parser.children_mut().push(ONode::Element { name: element_key(&tag_name), children: Vec::new(), attrs });
            } else {
                if parser.stack.len() > MAX_NESTED_TAGS {
                    return Err("Maximum nested tags exceeded".to_string());
                }
                let attrs = if tag_name != tag_exp { build_attributes(&tag_exp) } else { Vec::new() };
                parser.stack.push((element_key(&tag_name), Vec::new(), attrs));
            }
            text.clear();
            i = tag.close_index;
        }
        i += 1;
    }
    Ok(parser.root)
}

fn element_key(name: &[u16]) -> String {
    let name = s(name);
    if name == "__proto__" {
        "#__proto__".to_string()
    } else {
        name
    }
}

// ---------------------------------------------------------------------------------------------------------------
// XMLBuilder (preserveOrder, processEntities: false, suppressEmptyNode: true)

struct BuildOptions {
    format: bool,
    indent_by: String,
}

fn attr_to_str(attrs: &[(String, String)]) -> String {
    attrs.iter().map(|(name, value)| format!(" {name}=\"{value}\"")).collect()
}

fn arr_to_str(nodes: &[ONode], options: &BuildOptions, indentation: &str) -> String {
    let mut out = String::new();
    let mut previous_is_tag = false;
    for node in nodes {
        match node {
            ONode::Text(value) => {
                if previous_is_tag {
                    out.push_str(indentation);
                }
                out.push_str(&value.to_js_string());
                previous_is_tag = false;
            }
            ONode::Comment(comment) => {
                let mut text = comment.replace("--", "- -");
                if text.ends_with('-') {
                    text.push(' ');
                }
                out.push_str(indentation);
                out.push_str(&format!("<!--{text}-->"));
                previous_is_tag = true;
            }
            ONode::Pi { name, attrs } => {
                let indent = if name == "?xml" { "" } else { indentation };
                out.push_str(&format!("{indent}<{name}{}?>", attr_to_str(attrs)));
                previous_is_tag = true;
            }
            ONode::Element { name, children, attrs } => {
                let new_indentation = if indentation.is_empty() { String::new() } else { format!("{indentation}{}", options.indent_by) };
                let tag_start = format!("{indentation}<{name}{}", attr_to_str(attrs));
                let value = arr_to_str(children, options, &new_indentation);
                if value.is_empty() {
                    out.push_str(&format!("{tag_start}/>"));
                } else if value.ends_with('>') {
                    out.push_str(&format!("{tag_start}>{value}{indentation}</{name}>"));
                } else {
                    out.push_str(&tag_start);
                    out.push('>');
                    if !indentation.is_empty() && (value.contains("/>") || value.contains("</")) {
                        out.push_str(&format!("{indentation}{}{value}{indentation}", options.indent_by));
                    } else {
                        out.push_str(&value);
                    }
                    out.push_str(&format!("</{name}>"));
                }
                previous_is_tag = true;
            }
        }
    }
    out
}

fn to_xml(nodes: &[ONode], options: &BuildOptions) -> String {
    let indentation = if options.format && !options.indent_by.is_empty() { "\n" } else { "" };
    arr_to_str(nodes, options, indentation)
}

// ---------------------------------------------------------------------------------------------------------------
// textFileFormatting.ts

fn line_ending_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// `indentationOf`.
fn indentation_of(text: &str) -> String {
    let units = u(text);
    let mut tabs = false;
    let mut min_spaces: Option<usize> = None;
    for line in units.split(|unit| *unit == 10) {
        let line = line.strip_suffix(&[13u16]).unwrap_or(line);
        let indent = line.iter().take_while(|unit| **unit == 9 || **unit == 32).count();
        if indent > 0 && line.get(indent) == Some(&60) {
            if line[..indent].contains(&9) {
                tabs = true;
            }
            let count = indent;
            min_spaces = Some(min_spaces.map_or(count, |current| current.min(count)));
        }
    }
    if tabs {
        return "\t".to_string();
    }
    " ".repeat(min_spaces.unwrap_or(2))
}

fn normalize_builder_output(built: &str, source: &str) -> String {
    let line_ending = line_ending_of(source);
    let mut normalized = if built.starts_with('\n') && !source.starts_with('\n') && !source.starts_with("\r\n") { built[1..].to_string() } else { built.to_string() };
    normalized = normalized.replace('\n', line_ending);
    let has_final_newline = source.ends_with('\n');
    if has_final_newline && !normalized.ends_with(line_ending) {
        normalized.push_str(line_ending);
    }
    if !has_final_newline && normalized.ends_with(line_ending) {
        normalized.truncate(normalized.len() - line_ending.len());
    }
    normalized
}

/// What `formatXmlDocument` returns: the text (unchanged on failure) and the error to report.
pub struct Formatted {
    pub text: String,
    pub error: Option<String>,
}

/// `formatXmlDocument(text, formatter)`.
pub fn format_xml_document(text: &str, pretty: bool) -> Formatted {
    let units = u(text);
    if let Err(error) = validate(&units) {
        let col = error.col.map_or("undefined".to_string(), |col| col.to_string());
        return Formatted { text: text.to_string(), error: Some(format!("could not format invalid XML: {} at line {}, column {col}", error.message, error.line)) };
    }
    match parse_xml(&units) {
        Ok(parsed) => {
            let built = to_xml(&parsed, &BuildOptions { format: pretty, indent_by: indentation_of(text) });
            Formatted { text: normalize_builder_output(&built, text), error: None }
        }
        Err(message) => Formatted { text: text.to_string(), error: Some(format!("could not format XML: {message}")) },
    }
}

fn line_indent_at(source: &str, index: usize) -> String {
    let units = u(source);
    if units.is_empty() {
        return String::new();
    }
    let from = index.saturating_sub(1).min(units.len() - 1);
    let line_start = units[..=from].iter().rposition(|unit| *unit == 10).map_or(0, |at| at + 1);
    s(&units[line_start..].iter().copied().take_while(|unit| *unit == 9 || *unit == 32).collect::<Vec<_>>())
}

/// `autoIndentXmlFragment`.
pub fn auto_indent_fragment(source: &str, replacement: &str, insertion_index: usize, operation: &str) -> Formatted {
    if crate::js_coerce::js_trim(replacement).is_empty() {
        return Formatted { text: replacement.to_string(), error: None };
    }
    let wrapper = "WHMM_FORMAT_FRAGMENT";
    let wrapped = format!("<{wrapper}>{replacement}</{wrapper}>");
    let units = u(&wrapped);
    if let Err(error) = validate(&units) {
        return Formatted { text: replacement.to_string(), error: Some(format!("could not auto-indent invalid XML fragment: {}", error.message)) };
    }
    let fail = |message: String| Formatted { text: replacement.to_string(), error: Some(format!("could not auto-indent XML fragment: {message}")) };
    let parsed = match parse_xml(&units) {
        Ok(parsed) => parsed,
        Err(message) => return fail(message),
    };
    let children: &[ONode] = match parsed.first() {
        Some(ONode::Element { name, children, .. }) if name == wrapper => children,
        _ => &[],
    };
    let built = to_xml(children, &BuildOptions { format: true, indent_by: indentation_of(source) });
    let mut formatted = built.strip_prefix('\n').unwrap_or(&built).to_string();
    if formatted.ends_with('\n') {
        formatted.pop();
    }
    let line_ending = line_ending_of(source);
    let base_indent = line_indent_at(source, insertion_index);
    let aligned = formatted.replace('\n', &format!("{line_ending}{base_indent}"));
    let leading_run: String = replacement.chars().take_while(|ch| is_trim_char(*ch)).collect();
    let trailing_run: String = replacement.chars().rev().take_while(|ch| is_trim_char(*ch)).collect();
    let had_leading_newline = leading_run.contains('\n');
    let had_trailing_newline = trailing_run.contains('\n');
    let leading = if had_leading_newline || operation == "insertAfter" { format!("{line_ending}{base_indent}") } else { String::new() };
    let trailing = if had_trailing_newline || operation == "insertBefore" { format!("{line_ending}{base_indent}") } else { String::new() };
    Formatted { text: format!("{leading}{aligned}{trailing}"), error: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    /// `formatXmlDocument` and `autoIndentXmlFragment` of `textFileFormatting.ts` run on real fast-xml-parser 4.5: documents
    /// `[text, pretty, formatted, error]` and fragments `[source, fragment, index, operation, text, error]`.
    const BATTERY: &str = include_str!("xmlformat_battery.json");

    fn error_of(entry: &Json, at: usize) -> Option<String> {
        entry.as_arr().unwrap().get(at).and_then(Json::as_str).map(str::to_string)
    }

    #[test]
    fn formatters_match_fast_xml_parser() {
        let battery = Json::parse(BATTERY).unwrap();
        let mut failures: Vec<String> = Vec::new();
        for entry in battery.get("docs").and_then(Json::as_arr).unwrap() {
            let parts = entry.as_arr().unwrap();
            let doc = parts[0].as_str().unwrap();
            let pretty = matches!(parts[1], Json::Bool(true));
            let got = format_xml_document(doc, pretty);
            let (want_text, want_error) = (parts[2].as_str().unwrap(), error_of(entry, 3));
            // V8's own messages (a TypeError) are engine text.
            if got.text != want_text || got.error != want_error {
                failures.push(format!("{doc:?} pretty={pretty}: {:?} / {:?} != {want_text:?} / {want_error:?}", got.text, got.error));
            }
        }
        for entry in battery.get("frags").and_then(Json::as_arr).unwrap() {
            let parts = entry.as_arr().unwrap();
            let (source, fragment, op) = (parts[0].as_str().unwrap(), parts[1].as_str().unwrap(), parts[3].as_str().unwrap());
            let index = crate::js_coerce::to_number(parts.get(2)) as usize;
            let got = auto_indent_fragment(source, fragment, index, op);
            let (want_text, want_error) = (parts[4].as_str().unwrap(), error_of(entry, 5));
            if got.text != want_text || got.error != want_error {
                failures.push(format!("{source:?} {fragment:?} {index} {op}: {:?} / {:?} != {want_text:?} / {want_error:?}", got.text, got.error));
            }
        }
        assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n"));
    }
}
