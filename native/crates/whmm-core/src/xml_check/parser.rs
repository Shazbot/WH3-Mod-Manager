//! `XMLParser.parse(text, true)` plus the three value callbacks of `fileSyntaxChecks.ts`.
//! Options in effect: ignoreAttributes false, trimValues, processEntities (boolean-normalised limits),
//! no stopNodes / unpairedTags / removeNSPrefix / htmlEntities.
use super::doctype::{read_doctype, DocEntity, Throw, R};
use super::js::*;
use super::validator::{validate, ValidateOutcome};
use super::Kind;

#[derive(Debug, PartialEq, Eq)]
pub enum CollectOutcome {
    Values(Vec<Vec<u16>>),
    /// `parse` threw (validation failure or a parser-level throw).
    Throws,
}

const MAX_NESTED_TAGS: usize = 100;
const MAX_TOTAL_EXPANSIONS: usize = 1000;
const MAX_EXPANDED_LENGTH: i64 = 100000;

pub fn collect(kind: Kind, text: &[u16]) -> CollectOutcome {
    if !matches!(validate(text, false), ValidateOutcome::Valid) {
        return CollectOutcome::Throws;
    }
    let mut p = Parser { kind, out: Vec::new(), doc_entities: Vec::new(), expansions: 0, expanded_len: 0, nodes: Vec::new() };
    match p.parse_xml(text) {
        Ok(()) if !p.compress_throws() => CollectOutcome::Values(p.out),
        _ => CollectOutcome::Throws,
    }
}

struct Node {
    tagname: Vec<u16>,
    children: Vec<usize>,
}

struct Parser {
    kind: Kind,
    out: Vec<Vec<u16>>,
    doc_entities: Vec<DocEntity>,
    expansions: usize,
    expanded_len: i64,
    nodes: Vec<Node>,
}

struct TagData {
    tag_name: Vec<u16>,
    tag_exp: Vec<u16>,
    close_index: usize,
}

/// `tagExpWithClosingIndex`
fn tag_exp_with_closing(d: &[u16], i: usize, closing: &[u16]) -> Option<(Vec<u16>, usize)> {
    let mut boundary = 0u16;
    let mut exp = Vec::new();
    for index in i..d.len() {
        let mut ch = d[index];
        if boundary != 0 {
            if ch == boundary {
                boundary = 0;
            }
        } else if ch == 0x22 || ch == 0x27 {
            boundary = ch;
        } else if ch == closing[0] {
            if closing.len() > 1 {
                if at(d, index + 1) == Some(closing[1]) {
                    return Some((exp, index));
                }
            } else {
                return Some((exp, index));
            }
        } else if ch == 0x09 {
            ch = 0x20;
        }
        exp.push(ch);
    }
    None
}

fn read_tag_exp(d: &[u16], i: usize, closing: &[u16]) -> Option<TagData> {
    let (tag_exp, close_index) = tag_exp_with_closing(d, i + 1, closing)?;
    match tag_exp.iter().position(|&c| is_space(c)) {
        Some(sep) => Some(TagData {
            tag_name: tag_exp[..sep].to_vec(),
            tag_exp: trim_start(&tag_exp[sep + 1..]).to_vec(),
            close_index,
        }),
        None => Some(TagData { tag_name: tag_exp.clone(), tag_exp, close_index }),
    }
}

/// `findClosingIndex`: index of the last char of `s` after the first occurrence from `from`.
fn find_closing(d: &[u16], s: &str, from: usize) -> R<usize> {
    let pat = u(s);
    index_of(d, &pat, from).map(|p| p + pat.len() - 1).ok_or(Throw)
}

/// Replace every `alt;` form of `&(a|b|c);` with `repl`, JS `String.replace` semantics (no captures).
fn replace_matches(val: &[u16], matches: &[(usize, usize)], repl: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(val.len());
    let mut last = 0;
    for &(s, e) in matches {
        out.extend_from_slice(&val[last..s]);
        let mut k = 0;
        while k < repl.len() {
            if repl[k] == 0x24 && k + 1 < repl.len() {
                match repl[k + 1] {
                    0x24 => {
                        out.push(0x24);
                        k += 2;
                        continue;
                    }
                    0x26 => {
                        out.extend_from_slice(&val[s..e]);
                        k += 2;
                        continue;
                    }
                    0x60 => {
                        out.extend_from_slice(&val[..s]);
                        k += 2;
                        continue;
                    }
                    0x27 => {
                        out.extend_from_slice(&val[e..]);
                        k += 2;
                        continue;
                    }
                    _ => {}
                }
            }
            out.push(repl[k]);
            k += 1;
        }
        last = e;
    }
    out.extend_from_slice(&val[last..]);
    out
}

/// Non-overlapping matches of `&(alt1|alt2|...);` scanning left to right.
fn find_matches(val: &[u16], alts: &[Vec<u16>]) -> Vec<(usize, usize)> {
    let mut res = Vec::new();
    let mut p = 0;
    while p < val.len() {
        if val[p] == 0x26 {
            let hit = alts.iter().find_map(|a| {
                let e = p + 1 + a.len();
                (val.get(p + 1..e) == Some(a.as_slice()) && val.get(e) == Some(&0x3B)).then_some(e + 1)
            });
            if let Some(e) = hit {
                res.push((p, e));
                p = e;
                continue;
            }
        }
        p += 1;
    }
    res
}

impl Parser {
    fn on_text(&mut self, tag: &[u16], val: &[u16]) {
        let s = |t: &str| tag == u(t).as_slice();
        match self.kind {
            Kind::Wsmodel if s("material") || s("geometry") => self.out.push(val.to_vec()),
            Kind::Material if s("shader") || s("source") => {
                let ignored = ["commontextures/default_black.dds", "MASK_PATH", "commontextures\\default_black.dds"]
                    .iter()
                    .any(|x| val == u(x).as_slice());
                if !ignored && !val.ends_with(&u("test_mask.dds")) {
                    self.out.push(val.to_vec());
                }
            }
            _ => {}
        }
    }

    fn on_attr(&mut self, name: &[u16], val: &[u16]) {
        if self.kind == Kind::Vmd && (name == u("model").as_slice() || name == u("definition").as_slice()) {
            self.out.push(val.to_vec());
        }
    }

    fn replace_entities(&mut self, val: Vec<u16>) -> R<Vec<u16>> {
        let mut val = val;
        if !val.contains(&0x26) {
            return Ok(val);
        }
        for k in 0..self.doc_entities.len() {
            let name = self.doc_entities[k].name.clone();
            let repl = self.doc_entities[k].val.clone();
            let alts = [name];
            let ms = find_matches(&val, &alts);
            if !ms.is_empty() {
                self.expansions += ms.len();
                if self.expansions > MAX_TOTAL_EXPANSIONS {
                    return Err(Throw);
                }
                let before = val.len() as i64;
                val = replace_matches(&val, &ms, &repl);
                self.expanded_len += val.len() as i64 - before;
                if self.expanded_len > MAX_EXPANDED_LENGTH {
                    return Err(Throw);
                }
            }
        }
        if !val.contains(&0x26) {
            return Ok(val);
        }
        let std: [(&[&str], &str); 4] = [
            (&["apos", "#39", "#x27"], "'"),
            (&["gt", "#62", "#x3E"], ">"),
            (&["lt", "#60", "#x3C"], "<"),
            (&["quot", "#34", "#x22"], "\""),
        ];
        for (alts, repl) in std {
            let alts: Vec<Vec<u16>> = alts.iter().map(|a| u(a)).collect();
            let ms = find_matches(&val, &alts);
            if !ms.is_empty() {
                self.expansions += ms.len();
                if self.expansions > MAX_TOTAL_EXPANSIONS {
                    return Err(Throw);
                }
                val = replace_matches(&val, &ms, &u(repl));
            }
        }
        if !val.contains(&0x26) {
            return Ok(val);
        }
        let amp = find_matches(&val, &[u("amp"), u("#38"), u("#x26")]);
        Ok(replace_matches(&val, &amp, &u("&")))
    }

    /// `parseTextData`; `escape_entities` true skips the entity replacement (CDATA).
    fn parse_text_data(&mut self, val: &[u16], tag: &[u16], dont_trim: bool, escape_entities: bool) -> R<()> {
        let val = if dont_trim { val } else { trim(val) };
        if !val.is_empty() {
            let v = if escape_entities { val.to_vec() } else { self.replace_entities(val.to_vec())? };
            self.on_text(tag, &v);
        }
        Ok(())
    }

    /// `saveTextToParentTag`: clears `text`. A missing parent with pending text is a TypeError.
    fn save_text(&mut self, text: &mut Vec<u16>, cur: Option<usize>) -> R<()> {
        if !text.is_empty() {
            let c = cur.ok_or(Throw)?;
            let tag = self.nodes[c].tagname.clone();
            let t = std::mem::take(text);
            self.parse_text_data(&t, &tag, false, false)?;
        }
        Ok(())
    }

    fn add_child(&mut self, parent: Option<usize>, name: Vec<u16>) -> R<usize> {
        let p = parent.ok_or(Throw)?;
        let name = if name == u("__proto__") { u("#__proto__") } else { name };
        self.nodes.push(Node { tagname: name, children: Vec::new() });
        let id = self.nodes.len() - 1;
        self.nodes[p].children.push(id);
        Ok(id)
    }

    /// `buildAttributesMap` (callbacks and entity replacement only).
    fn build_attributes(&mut self, a: &[u16], tag: &[u16]) -> R<()> {
        let _ = tag;
        let mut last = 0usize;
        let n = a.len();
        while last < n {
            let mut s = last;
            // find next start: a char that is not whitespace and not '='
            while s < n && (is_space(a[s]) || a[s] == 0x3D) {
                s += 1;
            }
            if s >= n {
                break;
            }
            let mut k = s;
            while k < n && !is_space(a[k]) && a[k] != 0x3D {
                k += 1;
            }
            let name = &a[s..k];
            let m = (k..n).find(|&x| !is_space(a[x])).unwrap_or(n);
            let mut end = m;
            let mut value: Option<&[u16]> = None;
            if m < n && a[m] == 0x3D {
                let q = (m + 1..n).find(|&x| !is_space(a[x])).unwrap_or(n);
                if q < n && (a[q] == 0x22 || a[q] == 0x27) {
                    if let Some(rel) = a[q + 1..].iter().position(|&c| c == a[q]) {
                        value = Some(&a[q + 1..q + 1 + rel]);
                        end = q + 1 + rel + 1;
                    }
                }
            }
            last = end;
            if let Some(v) = value {
                let v = self.replace_entities(trim(v).to_vec())?;
                self.on_attr(name, &v);
            }
        }
        Ok(())
    }

    fn parse_xml(&mut self, input: &[u16]) -> R<()> {
        // xmlData.replace(/\r\n?/g, "\n")
        let mut d: Vec<u16> = Vec::with_capacity(input.len());
        let mut k = 0;
        while k < input.len() {
            if input[k] == 0x0D {
                d.push(0x0A);
                if input.get(k + 1) == Some(&0x0A) {
                    k += 1;
                }
            } else {
                d.push(input[k]);
            }
            k += 1;
        }
        let d = &d[..];
        self.nodes.push(Node { tagname: u("!xml"), children: Vec::new() });
        let mut cur: Option<usize> = Some(0);
        let mut stack: Vec<Option<usize>> = Vec::new();
        let mut text: Vec<u16> = Vec::new();
        let mut i = 0usize;
        while i < d.len() {
            let ch = d[i];
            if ch != 0x3C {
                text.push(ch);
                i += 1;
                continue;
            }
            if is(d, i + 1, '/') {
                let close = find_closing(d, ">", i)?;
                if cur.is_some() {
                    self.save_text(&mut text, cur)?;
                }
                cur = stack.pop().flatten();
                text.clear();
                i = close;
            } else if is(d, i + 1, '?') {
                let tag = read_tag_exp(d, i, &u("?>")).ok_or(Throw)?;
                self.save_text(&mut text, cur)?;
                if tag.tag_name != tag.tag_exp {
                    self.build_attributes(&tag.tag_exp, &tag.tag_name)?;
                }
                self.add_child(cur, tag.tag_name.clone())?;
                i = tag.close_index + 1;
            } else if starts_with_at(d, "!--", i + 1) {
                i = find_closing(d, "-->", i + 4)?;
            } else if starts_with_at(d, "!D", i + 1) {
                let (ents, ni) = read_doctype(d, i)?;
                self.doc_entities = ents;
                i = ni;
            } else if starts_with_at(d, "![", i + 1) {
                let close = find_closing(d, "]]>", i)? - 2;
                let exp = substring(d, i + 9, close).to_vec();
                self.save_text(&mut text, cur)?;
                let c = cur.ok_or(Throw)?;
                let tag = self.nodes[c].tagname.clone();
                self.parse_text_data(&exp, &tag, true, true)?;
                i = close + 2;
            } else {
                let tag = read_tag_exp(d, i, &u(">")).ok_or(Throw)?;
                let mut tag_name = tag.tag_name;
                let mut tag_exp = tag.tag_exp;
                if tag_name == u("#text") {
                    return Err(Throw);
                }
                if cur.is_some() && !text.is_empty() {
                    if let Some(c) = cur {
                        if self.nodes[c].tagname != u("!xml") {
                            self.save_text(&mut text, cur)?;
                        }
                    }
                }
                if !tag_exp.is_empty() && tag_exp.last() == Some(&0x2F) {
                    if tag_name.last() == Some(&0x2F) {
                        tag_name.pop();
                        tag_exp = tag_name.clone();
                    } else {
                        tag_exp.pop();
                    }
                    if tag_name != tag_exp {
                        self.build_attributes(&tag_exp, &tag_name)?;
                    }
                    self.add_child(cur, tag_name)?;
                } else {
                    if stack.len() > MAX_NESTED_TAGS {
                        return Err(Throw);
                    }
                    stack.push(cur);
                    if tag_name != tag_exp {
                        self.build_attributes(&tag_exp, &tag_name)?;
                    }
                    let id = self.add_child(cur, tag_name)?;
                    cur = Some(id);
                }
                text.clear();
                i = tag.close_index;
            }
            i += 1;
        }
        Ok(())
    }

    /// `compress` in node2json.js throws when a sibling follows an own `hasOwnProperty` key.
    fn compress_throws(&self) -> bool {
        const PROTO: [&str; 11] = [
            "constructor", "__defineGetter__", "__defineSetter__", "hasOwnProperty", "__lookupGetter__", "__lookupSetter__",
            "isPrototypeOf", "propertyIsEnumerable", "toString", "valueOf", "toLocaleString",
        ];
        let has_own = u("hasOwnProperty");
        for node in &self.nodes {
            let mut own: std::collections::HashSet<&[u16]> = std::collections::HashSet::new();
            for &c in &node.children {
                let p = self.nodes[c].tagname.as_slice();
                let defined = own.contains(p) || PROTO.iter().any(|x| p == u(x).as_slice());
                if defined && own.contains(has_own.as_slice()) {
                    return true;
                }
                own.insert(p);
            }
        }
        false
    }
}
