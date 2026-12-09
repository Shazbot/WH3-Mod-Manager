//! `DocTypeReader.js` (constructed with the normalised processEntities object, so
//! `suppressValidationErr` is false and only `maxEntitySize` applies).
use super::js::*;

/// A JavaScript `throw`; the message is what `error.message` would be (only the tree mode reports it).
#[derive(Debug)]
pub struct Throw(pub String);
pub type R<T> = Result<T, Throw>;

impl Throw {
    pub fn new(message: impl Into<String>) -> Throw {
        Throw(message.into())
    }
}

fn text(d: &[u16]) -> String {
    String::from_utf16_lossy(d)
}

/// `"${xmlData[i]}"` in a message: `undefined` past the end.
fn char_at(d: &[u16], i: usize) -> String {
    at(d, i).map(|c| text(&[c])).unwrap_or_else(|| "undefined".into())
}

pub struct DocEntity {
    pub name: Vec<u16>,
    pub val: Vec<u16>,
}

const MAX_ENTITY_SIZE: usize = 10000;

fn has_seq(d: &[u16], seq: &str, i: usize) -> bool {
    starts_with_at(d, seq, i + 1)
}

fn skip_ws(d: &[u16], mut i: usize) -> usize {
    while i < d.len() && is_space(d[i]) {
        i += 1;
    }
    i
}

/// Returns the entities (insertion order, a redefinition keeps its slot) and the final `i`.
/// `limits` is `processEntities.enabled`: the entity size limit only applies when entities are processed.
pub fn read_doctype(d: &[u16], mut i: usize, limits: bool) -> R<(Vec<DocEntity>, usize)> {
    let mut entities: Vec<DocEntity> = Vec::new();
    if !starts_with_at(d, "OCTYPE", i + 3) {
        return Err(Throw::new("Invalid Tag instead of DOCTYPE"));
    }
    i += 9;
    let mut angle: i64 = 1;
    let mut has_body = false;
    let mut comment = false;
    while i < d.len() {
        let c = d[i];
        if c == 0x3C && !comment {
            if has_body && has_seq(d, "!ENTITY", i) {
                i += 7;
                let (name, val, ni) = read_entity_exp(d, i + 1, limits)?;
                i = ni;
                if !val.contains(&0x26) {
                    match entities.iter_mut().find(|e| e.name == name) {
                        Some(e) => e.val = val,
                        None => entities.push(DocEntity { name, val }),
                    }
                }
            } else if has_body && has_seq(d, "!ELEMENT", i) {
                i += 8;
                i = read_element_exp(d, i + 1)?;
            } else if has_body && has_seq(d, "!ATTLIST", i) {
                i += 8;
            } else if has_body && has_seq(d, "!NOTATION", i) {
                i += 9;
                i = read_notation_exp(d, i + 1)?;
            } else if has_seq(d, "!--", i) {
                comment = true;
            } else {
                return Err(Throw::new("Invalid DOCTYPE"));
            }
            angle += 1;
        } else if c == 0x3E {
            if comment {
                if i >= 2 && d[i - 1] == 0x2D && d[i - 2] == 0x2D {
                    comment = false;
                    angle -= 1;
                }
            } else {
                angle -= 1;
            }
            if angle == 0 {
                break;
            }
        } else if c == 0x5B {
            has_body = true;
        }
        i += 1;
    }
    if angle != 0 {
        return Err(Throw::new("Unclosed DOCTYPE"));
    }
    Ok((entities, i))
}

fn read_entity_exp(d: &[u16], mut i: usize, limits: bool) -> R<(Vec<u16>, Vec<u16>, usize)> {
    i = skip_ws(d, i);
    let s = i;
    while i < d.len() && !is_space(d[i]) && d[i] != 0x22 && d[i] != 0x27 {
        i += 1;
    }
    let name = d[s..i].to_vec();
    if !is_name(&name) {
        return Err(Throw(format!("Invalid entity name {}", text(&name))));
    }
    i = skip_ws(d, i);
    if to_upper(substring(d, i, i + 6)) == u("SYSTEM") {
        return Err(Throw::new("External entities are not supported"));
    } else if is(d, i, '%') {
        return Err(Throw::new("Parameter entities are not supported"));
    }
    let (ni, val) = read_identifier_val(d, i, "entity")?;
    if limits && val.len() > MAX_ENTITY_SIZE {
        return Err(Throw(format!(
            "Entity \"{}\" size ({}) exceeds maximum allowed size ({MAX_ENTITY_SIZE})",
            text(&name),
            val.len()
        )));
    }
    Ok((name, val, ni - 1))
}

fn read_identifier_val(d: &[u16], mut i: usize, kind: &str) -> R<(usize, Vec<u16>)> {
    let q = match at(d, i) {
        Some(c @ (0x22 | 0x27)) => c,
        _ => return Err(Throw(format!("Expected quoted string, found \"{}\"", char_at(d, i)))),
    };
    i += 1;
    let s = i;
    while i < d.len() && d[i] != q {
        i += 1;
    }
    if at(d, i) != Some(q) {
        return Err(Throw(format!("Unterminated {kind} value")));
    }
    Ok((i + 1, d[s..i].to_vec()))
}

fn read_notation_exp(d: &[u16], mut i: usize) -> R<usize> {
    i = skip_ws(d, i);
    let s = i;
    while i < d.len() && !is_space(d[i]) {
        i += 1;
    }
    if !is_name(&d[s..i]) {
        return Err(Throw(format!("Invalid entity name {}", text(&d[s..i]))));
    }
    i = skip_ws(d, i);
    let ident = to_upper(substring(d, i, i + 6));
    let public = ident == u("PUBLIC");
    let system = ident == u("SYSTEM");
    if !public && !system {
        return Err(Throw(format!("Expected SYSTEM or PUBLIC, found \"{}\"", text(&ident))));
    }
    i += ident.len();
    i = skip_ws(d, i);
    if public {
        i = read_identifier_val(d, i, "publicIdentifier")?.0;
        i = skip_ws(d, i);
        if is(d, i, '"') || is(d, i, '\'') {
            i = read_identifier_val(d, i, "systemIdentifier")?.0;
        }
    } else {
        let (ni, sys) = read_identifier_val(d, i, "systemIdentifier")?;
        i = ni;
        if sys.is_empty() {
            return Err(Throw::new("Missing mandatory system identifier for SYSTEM notation"));
        }
    }
    Ok(i - 1)
}

fn read_element_exp(d: &[u16], mut i: usize) -> R<usize> {
    i = skip_ws(d, i);
    let s = i;
    while i < d.len() && !is_space(d[i]) {
        i += 1;
    }
    if !is_name(&d[s..i]) {
        return Err(Throw(format!("Invalid element name: \"{}\"", text(&d[s..i]))));
    }
    i = skip_ws(d, i);
    if is(d, i, 'E') && has_seq(d, "MPTY", i) {
        i += 4;
    } else if is(d, i, 'A') && has_seq(d, "NY", i) {
        i += 2;
    } else if is(d, i, '(') {
        i += 1;
        while i < d.len() && d[i] != 0x29 {
            i += 1;
        }
        if !is(d, i, ')') {
            return Err(Throw::new("Unterminated content model"));
        }
    } else {
        return Err(Throw(format!("Invalid Element Expression, found \"{}\"", char_at(d, i))));
    }
    Ok(i)
}
