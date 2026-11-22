//! `fast-xml-parser/src/validator.js`, branch for branch.
use super::js::*;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError {
    pub code: &'static str,
    pub msg: Vec<u16>,
    pub line: u32,
    pub col: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ValidateOutcome {
    Valid,
    Invalid(XmlError),
    /// The JS code would throw a TypeError (`attrNames.hasOwnProperty` shadowed by an attribute).
    Throws,
}

/// Internal early exit.
enum Stop {
    Err(XmlError),
    Throw,
}

struct AttrErr {
    code: &'static str,
    msg: Vec<u16>,
    pos: usize,
}

enum AttrStop {
    Err(AttrErr),
    Throw,
}

fn err_at(d: &[u16], code: &'static str, msg: Vec<u16>, pos: usize) -> Stop {
    let (line, col) = line_col(d, pos);
    Stop::Err(XmlError { code, msg, line, col: Some(col) })
}

fn cat(parts: &[&[u16]]) -> Vec<u16> {
    parts.concat()
}

pub fn validate(input: &[u16], allow_boolean: bool) -> ValidateOutcome {
    match run(input, allow_boolean) {
        Ok(()) => ValidateOutcome::Valid,
        Err(Stop::Err(e)) => ValidateOutcome::Invalid(e),
        Err(Stop::Throw) => ValidateOutcome::Throws,
    }
}

fn is_ws4(c: Option<u16>) -> bool {
    matches!(c, Some(0x20 | 0x09 | 0x0A | 0x0D))
}

fn run(input: &[u16], allow_boolean: bool) -> Result<(), Stop> {
    let d = if is(input, 0, '\u{feff}') { &input[1..] } else { input };
    let n = d.len();
    let mut tags: Vec<(Vec<u16>, usize)> = Vec::new();
    let mut tag_found = false;
    let mut reached_root = false;
    let mut i = 0usize;

    while i < n {
        if is(d, i, '<') && is(d, i + 1, '?') {
            i = read_pi(d, i + 2)?;
        } else if is(d, i, '<') {
            let tag_start = i;
            i += 1;
            if is(d, i, '!') {
                i = read_comment_cdata(d, i);
                i += 1;
                continue;
            }
            let mut closing = false;
            if is(d, i, '/') {
                closing = true;
                i += 1;
            }
            let name_start = i;
            while i < n && !matches!(d[i], 0x3E | 0x20 | 0x09 | 0x0A | 0x0D) {
                i += 1;
            }
            let mut tag_name: &[u16] = trim(&d[name_start..i]);
            if tag_name.last() == Some(&0x2F) {
                tag_name = &tag_name[..tag_name.len() - 1];
                i -= 1;
            }
            if !is_name(tag_name) {
                let msg = if trim(tag_name).is_empty() {
                    u("Invalid space after '<'.")
                } else {
                    cat(&[&u("Tag '"), tag_name, &u("' is an invalid name.")])
                };
                return Err(err_at(d, "InvalidTag", msg, i));
            }
            let attr_start = i;
            let (attr_end, tag_closed) = match read_attribute_str(d, i) {
                Some(r) => r,
                None => {
                    return Err(err_at(d, "InvalidAttr", cat(&[&u("Attributes for '"), tag_name, &u("' have open quote.")]), i))
                }
            };
            i = attr_end;
            let attr_str = &d[attr_start..attr_end];

            if attr_str.last() == Some(&0x2F) {
                let stripped = &attr_str[..attr_str.len() - 1];
                match validate_attribute_string(stripped, allow_boolean) {
                    Ok(()) => tag_found = true,
                    Err(AttrStop::Throw) => return Err(Stop::Throw),
                    Err(AttrStop::Err(e)) => return Err(err_at(d, e.code, e.msg, attr_start + e.pos)),
                }
            } else if closing {
                if !tag_closed {
                    return Err(err_at(d, "InvalidTag", cat(&[&u("Closing tag '"), tag_name, &u("' doesn't have proper closing.")]), i));
                } else if !trim(attr_str).is_empty() {
                    return Err(err_at(
                        d,
                        "InvalidTag",
                        cat(&[&u("Closing tag '"), tag_name, &u("' can't have attributes or invalid starting.")]),
                        tag_start,
                    ));
                } else if tags.is_empty() {
                    return Err(err_at(d, "InvalidTag", cat(&[&u("Closing tag '"), tag_name, &u("' has not been opened.")]), tag_start));
                } else {
                    let (otg_name, otg_pos) = tags.pop().unwrap();
                    if tag_name != otg_name.as_slice() {
                        let (ol, oc) = line_col(d, otg_pos);
                        let msg = cat(&[
                            &u("Expected closing tag '"),
                            &otg_name,
                            &u(&format!("' (opened in line {ol}, col {oc}) instead of closing tag '")),
                            tag_name,
                            &u("'."),
                        ]);
                        return Err(err_at(d, "InvalidTag", msg, tag_start));
                    }
                    if tags.is_empty() {
                        reached_root = true;
                    }
                }
            } else {
                match validate_attribute_string(attr_str, allow_boolean) {
                    Ok(()) => {}
                    Err(AttrStop::Throw) => return Err(Stop::Throw),
                    Err(AttrStop::Err(e)) => return Err(err_at(d, e.code, e.msg, attr_start + e.pos)),
                }
                if reached_root {
                    return Err(err_at(d, "InvalidXml", u("Multiple possible root nodes found."), i));
                }
                tags.push((tag_name.to_vec(), tag_start));
                tag_found = true;
            }

            // skip tag text value
            i += 1;
            while i < n {
                if d[i] == 0x3C {
                    if is(d, i + 1, '!') {
                        i += 1;
                        i = read_comment_cdata(d, i);
                        i += 1;
                        continue;
                    } else if is(d, i + 1, '?') {
                        i += 1;
                        i = read_pi(d, i)?;
                    } else {
                        break;
                    }
                } else if d[i] == 0x26 {
                    match validate_ampersand(d, i) {
                        None => return Err(err_at(d, "InvalidChar", u("char '&' is not expected."), i)),
                        Some(after) => i = after,
                    }
                } else if reached_root && !is_ws4(Some(d[i])) {
                    return Err(err_at(d, "InvalidXml", u("Extra text at the end"), i));
                }
                i += 1;
            }
            if is(d, i, '<') {
                i -= 1;
            }
        } else if is_ws4(at(d, i)) {
            // whitespace between tags
        } else {
            let msg = cat(&[&u("char '"), &d[i..i + 1], &u("' is not expected.")]);
            return Err(err_at(d, "InvalidChar", msg, i));
        }
        i += 1;
    }

    if !tag_found {
        return Err(Stop::Err(XmlError { code: "InvalidXml", msg: u("Start tag expected."), line: 1, col: None }));
    } else if tags.len() == 1 {
        return Err(err_at(d, "InvalidTag", cat(&[&u("Unclosed tag '"), &tags[0].0, &u("'.")]), tags[0].1));
    } else if !tags.is_empty() {
        // JSON.stringify(names, null, 4) with newlines removed
        let mut s = u("[");
        for (k, (name, _)) in tags.iter().enumerate() {
            if k > 0 {
                s.push(b',' as u16);
            }
            s.extend(u("    "));
            json_string(name, &mut s);
        }
        s.push(b']' as u16);
        let msg = cat(&[&u("Invalid '"), &s, &u("' found.")]);
        return Err(Stop::Err(XmlError { code: "InvalidXml", msg, line: 1, col: Some(1) }));
    }
    Ok(())
}

fn read_pi(d: &[u16], mut i: usize) -> Result<usize, Stop> {
    let start = i;
    while i < d.len() {
        if d[i] == 0x3F || d[i] == 0x20 {
            if i > 5 && d[start..i] == u("xml")[..] {
                return Err(err_at(d, "InvalidXml", u("XML declaration allowed only at the start of the document."), i));
            } else if d[i] == 0x3F && is(d, i + 1, '>') {
                i += 1;
                break;
            }
        }
        i += 1;
    }
    Ok(i)
}

fn read_comment_cdata(d: &[u16], mut i: usize) -> usize {
    let n = d.len();
    if n > i + 5 && is(d, i + 1, '-') && is(d, i + 2, '-') {
        i += 3;
        while i < n {
            if d[i] == 0x2D && is(d, i + 1, '-') && is(d, i + 2, '>') {
                i += 2;
                break;
            }
            i += 1;
        }
    } else if n > i + 8 && starts_with_at(d, "DOCTYPE", i + 1) {
        let mut count = 1;
        i += 8;
        while i < n {
            if d[i] == 0x3C {
                count += 1;
            } else if d[i] == 0x3E {
                count -= 1;
                if count == 0 {
                    break;
                }
            }
            i += 1;
        }
    } else if n > i + 9 && starts_with_at(d, "[CDATA[", i + 1) {
        i += 8;
        while i < n {
            if d[i] == 0x5D && is(d, i + 1, ']') && is(d, i + 2, '>') {
                i += 2;
                break;
            }
            i += 1;
        }
    }
    i
}

/// Returns (index, tagClosed), or None when a quote is left open.
fn read_attribute_str(d: &[u16], mut i: usize) -> Option<(usize, bool)> {
    let mut start_char = 0u16;
    let mut closed = false;
    while i < d.len() {
        let c = d[i];
        if c == 0x22 || c == 0x27 {
            if start_char == 0 {
                start_char = c;
            } else if start_char == c {
                start_char = 0;
            }
        } else if c == 0x3E && start_char == 0 {
            closed = true;
            break;
        }
        i += 1;
    }
    if start_char != 0 {
        None
    } else {
        Some((i, closed))
    }
}

struct AttrMatch {
    start: usize,
    ws_len: usize,
    name: (usize, usize),
    g3: bool,
    g4: bool,
    end: usize,
}

fn skip_ws(s: &[u16], mut i: usize) -> usize {
    while i < s.len() && is_space(s[i]) {
        i += 1;
    }
    i
}

/// `/(\s*)([^\s=]+)(\s*=)?(\s*(['"])(([\s\S])*?)\5)?/g` match attempt at `s`.
fn match_attr_at(a: &[u16], s: usize) -> Option<AttrMatch> {
    let j = skip_ws(a, s);
    let mut k = j;
    while k < a.len() && !is_space(a[k]) && a[k] != 0x3D {
        k += 1;
    }
    if k == j {
        return None;
    }
    let m = skip_ws(a, k);
    let (g3, p3) = if m < a.len() && a[m] == 0x3D { (true, m + 1) } else { (false, k) };
    let q = skip_ws(a, p3);
    if q < a.len() && (a[q] == 0x22 || a[q] == 0x27) {
        if let Some(rel) = a[q + 1..].iter().position(|&c| c == a[q]) {
            return Some(AttrMatch { start: s, ws_len: j - s, name: (j, k), g3, g4: true, end: q + 1 + rel + 1 });
        }
    }
    Some(AttrMatch { start: s, ws_len: j - s, name: (j, k), g3, g4: false, end: p3 })
}

fn validate_attribute_string(a: &[u16], allow_boolean: bool) -> Result<(), AttrStop> {
    let mut seen: HashSet<&[u16]> = HashSet::new();
    let mut has_own_shadowed = false;
    let mut last = 0usize;
    while last < a.len() {
        let mut found = None;
        let mut s = last;
        while s < a.len() {
            if let Some(m) = match_attr_at(a, s) {
                found = Some(m);
                break;
            }
            s += 1;
        }
        let Some(m) = found else { break };
        last = m.end;
        let name = &a[m.name.0..m.name.1];
        let pos = m.start + m.ws_len;
        let mk = |code, msg: Vec<u16>| AttrStop::Err(AttrErr { code, msg, pos });
        if m.ws_len == 0 {
            return Err(mk("InvalidAttr", cat(&[&u("Attribute '"), name, &u("' has no space in starting.")])));
        } else if m.g3 && !m.g4 {
            return Err(mk("InvalidAttr", cat(&[&u("Attribute '"), name, &u("' is without value.")])));
        } else if !m.g3 && !allow_boolean {
            return Err(mk("InvalidAttr", cat(&[&u("boolean attribute '"), name, &u("' is not allowed.")])));
        }
        if !is_name(name) {
            return Err(mk("InvalidAttr", cat(&[&u("Attribute '"), name, &u("' is an invalid name.")])));
        }
        // attrNames.hasOwnProperty(attrName) on a plain object
        if has_own_shadowed {
            return Err(AttrStop::Throw);
        }
        if name == u("__proto__").as_slice() {
            // `attrNames.__proto__ = 1` is a no-op, so it is never "own": no duplicate is ever found
        } else if seen.contains(name) {
            return Err(mk("InvalidAttr", cat(&[&u("Attribute '"), name, &u("' is repeated.")])));
        } else {
            seen.insert(name);
            if name == u("hasOwnProperty").as_slice() {
                has_own_shadowed = true;
            }
        }
    }
    Ok(())
}

fn validate_number_ampersand(d: &[u16], mut i: usize) -> Option<usize> {
    let hex = is(d, i, 'x');
    if hex {
        i += 1;
    }
    while i < d.len() {
        let c = d[i];
        if c == 0x3B {
            return Some(i);
        }
        let ok = matches!(c, 0x30..=0x39) || (hex && matches!(c, 0x41..=0x46 | 0x61..=0x66));
        if !ok {
            break;
        }
        i += 1;
    }
    None
}

fn validate_ampersand(d: &[u16], mut i: usize) -> Option<usize> {
    i += 1;
    if is(d, i, ';') {
        return None;
    }
    if is(d, i, '#') {
        return validate_number_ampersand(d, i + 1);
    }
    let mut count = 0;
    while i < d.len() {
        if is_word(d[i]) && count < 20 {
            i += 1;
            count += 1;
            continue;
        }
        if d[i] == 0x3B {
            break;
        }
        return None;
    }
    Some(i)
}
