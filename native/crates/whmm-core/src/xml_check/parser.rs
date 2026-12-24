//! `XMLParser.parse(text, true)` plus the three value callbacks of `fileSyntaxChecks.ts`.
//! Options in effect: ignoreAttributes false, trimValues, processEntities (boolean-normalised limits),
//! no stopNodes / unpairedTags / removeNSPrefix / htmlEntities.
//!
//! The same tokenizer also has a tree mode ([`parse_tree`], S17-1a): `XMLParser.parse(text)` with no validation and
//! `{ignoreAttributes: false, attributeNamePrefix: "@_", processEntities: false, parseAttributeValue: false,
//! trimValues: true, textNodeName: "#text", isArray}`. `add_child`, `save_text` and `build_attributes` then record a
//! node tree instead of calling the value callbacks, and `tree::compress` shapes it like `node2json.compress`.
use super::doctype::{read_doctype, DocEntity, Throw, R};
use super::tree::{compress, Child, TNode, XmlValue};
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
    let mut p = Parser::new(kind, false);
    match p.parse_xml(text) {
        Ok(()) => CollectOutcome::Values(p.out),
        Err(_) => CollectOutcome::Throws,
    }
}

/// `new XMLParser({...options above, isArray}).parse(text)`. `Err` carries the JavaScript `error.message`.
/// `parseTagValue` is not applied: tag text stays a string (see `tree::compress`).
pub fn parse_tree(text: &str, is_array: &dyn Fn(&str) -> bool) -> Result<XmlValue, String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut p = Parser::new(Kind::Xml, true);
    p.parse_xml(&units).map_err(|t| t.0)?;
    Ok(compress(&p.nodes, 0, is_array))
}

/// A node of `XMLParser.parse` with `preserveOrder: true`: a text node or an element, in document order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderedNode {
    Text(String),
    Element { name: String, attrs: Vec<(String, String)>, children: Vec<OrderedNode> },
}

/// [`parse_tree`]'s options with `preserveOrder: true`: the children of the document. Unlike the plain tree, a
/// processing instruction has an empty text child and so does an empty CDATA section. Nesting is bounded by the
/// parser's maximum number of nested tags.
pub fn parse_ordered(text: &str) -> Result<Vec<OrderedNode>, String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut p = Parser::new(Kind::Xml, true);
    p.ordered = true;
    p.parse_xml(&units).map_err(|t| t.0)?;
    Ok(ordered_children(&mut p.nodes, 0))
}

fn ordered_children(nodes: &mut [TNode], id: usize) -> Vec<OrderedNode> {
    let s = |units: &[u16]| String::from_utf16_lossy(units);
    std::mem::take(&mut nodes[id].children)
        .into_iter()
        .map(|child| match child {
            Child::Text(text) => OrderedNode::Text(s(&text)),
            Child::Node(c) => OrderedNode::Element {
                name: s(&nodes[c].tagname),
                attrs: nodes[c].attrs.iter().map(|(n, v)| (s(n), s(v))).collect(),
                children: ordered_children(nodes, c),
            },
        })
        .collect()
}

type Node = TNode;

struct Parser {
    kind: Kind,
    /// Tree mode: nodes keep children and attributes, text goes into the node, entities are not processed.
    tree: bool,
    /// Tree mode for [`parse_ordered`].
    ordered: bool,
    out: Vec<Vec<u16>>,
    doc_entities: Vec<DocEntity>,
    expansions: usize,
    expanded_len: i64,
    nodes: Vec<Node>,
    /// Attributes built for the tag about to be added (tree mode).
    pending_attrs: Vec<(Vec<u16>, Vec<u16>)>,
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
fn find_closing(d: &[u16], s: &str, from: usize, message: &str) -> R<usize> {
    let pat = u(s);
    index_of(d, &pat, from).map(|p| p + pat.len() - 1).ok_or_else(|| Throw::new(message))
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

const NO_CHILD: &str = "Cannot read properties of undefined (reading 'child')";
const NO_ADD_CHILD: &str = "Cannot read properties of undefined (reading 'addChild')";
const NO_TAGNAME: &str = "Cannot read properties of undefined (reading 'tagname')";

fn expansion_limit(count: usize) -> Throw {
    Throw(format!("Entity expansion limit exceeded: {count} > {MAX_TOTAL_EXPANSIONS}"))
}

impl Parser {
    fn new(kind: Kind, tree: bool) -> Parser {
        Parser {
            kind,
            tree,
            ordered: false,
            out: Vec::new(),
            doc_entities: Vec::new(),
            expansions: 0,
            expanded_len: 0,
            nodes: Vec::new(),
            pending_attrs: Vec::new(),
        }
    }

    fn on_text(&mut self, node: usize, tag: &[u16], val: &[u16]) {
        if self.tree {
            self.nodes[node].children.push(Child::Text(val.to_vec()));
            return;
        }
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
        if self.tree {
            // `attrs[aName] = value`: a repeated name keeps its first position and takes the last value.
            match self.pending_attrs.iter_mut().find(|(n, _)| n == name) {
                Some(slot) => slot.1 = val.to_vec(),
                None => self.pending_attrs.push((name.to_vec(), val.to_vec())),
            }
            return;
        }
        if self.kind == Kind::Vmd && (name == u("model").as_slice() || name == u("definition").as_slice()) {
            self.out.push(val.to_vec());
        }
    }

    fn replace_entities(&mut self, val: Vec<u16>) -> R<Vec<u16>> {
        let mut val = val;
        if self.tree || !val.contains(&0x26) {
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
                    return Err(expansion_limit(self.expansions));
                }
                let before = val.len() as i64;
                val = replace_matches(&val, &ms, &repl);
                self.expanded_len += val.len() as i64 - before;
                if self.expanded_len > MAX_EXPANDED_LENGTH {
                    return Err(Throw(format!(
                        "Total expanded content size exceeded: {} > {MAX_EXPANDED_LENGTH}",
                        self.expanded_len
                    )));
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
                    return Err(expansion_limit(self.expansions));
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
    fn parse_text_data(&mut self, node: usize, val: &[u16], tag: &[u16], dont_trim: bool, escape_entities: bool) -> R<()> {
        let val = if dont_trim { val } else { trim(val) };
        if !val.is_empty() {
            let v = if escape_entities { val.to_vec() } else { self.replace_entities(val.to_vec())? };
            self.on_text(node, tag, &v);
        }
        Ok(())
    }

    /// `saveTextToParentTag`: clears `text`. A missing parent with pending text is a TypeError.
    fn save_text(&mut self, text: &mut Vec<u16>, cur: Option<usize>) -> R<()> {
        if !text.is_empty() {
            let c = cur.ok_or_else(|| Throw::new(NO_CHILD))?;
            let tag = self.nodes[c].tagname.clone();
            let t = std::mem::take(text);
            self.parse_text_data(c, &t, &tag, false, false)?;
        }
        Ok(())
    }

    fn add_child(&mut self, parent: Option<usize>, name: Vec<u16>) -> R<usize> {
        let parent = parent.ok_or_else(|| Throw::new(NO_ADD_CHILD))?;
        let name = if name == u("__proto__") { u("#__proto__") } else { name };
        let attrs = std::mem::take(&mut self.pending_attrs);
        self.nodes.push(Node { tagname: name, children: Vec::new(), attrs });
        let id = self.nodes.len() - 1;
        if self.tree {
            self.nodes[parent].children.push(Child::Node(id));
        }
        Ok(id)
    }

    /// `buildAttributesMap` (callbacks and entity replacement only).
    fn build_attributes(&mut self, a: &[u16], tag: &[u16]) -> R<()> {
        let _ = tag;
        self.pending_attrs.clear();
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
        self.nodes.push(Node { tagname: u("!xml"), children: Vec::new(), attrs: Vec::new() });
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
                let close = find_closing(d, ">", i, "Closing Tag is not closed.")?;
                if cur.is_some() {
                    self.save_text(&mut text, cur)?;
                }
                cur = stack.pop().flatten();
                text.clear();
                i = close;
            } else if is(d, i + 1, '?') {
                let tag = read_tag_exp(d, i, &u("?>")).ok_or_else(|| Throw::new("Pi Tag is not closed."))?;
                self.save_text(&mut text, cur)?;
                if tag.tag_name != tag.tag_exp {
                    self.build_attributes(&tag.tag_exp, &tag.tag_name)?;
                }
                let id = self.add_child(cur, tag.tag_name.clone())?;
                if self.ordered {
                    self.nodes[id].children.push(Child::Text(Vec::new()));
                }
                i = tag.close_index + 1;
            } else if starts_with_at(d, "!--", i + 1) {
                i = find_closing(d, "-->", i + 4, "Comment is not closed.")?;
            } else if starts_with_at(d, "!D", i + 1) {
                let (ents, ni) = read_doctype(d, i, !self.tree)?;
                self.doc_entities = ents;
                i = ni;
            } else if starts_with_at(d, "![", i + 1) {
                let close = find_closing(d, "]]>", i, "CDATA is not closed.")? - 2;
                let exp = substring(d, i + 9, close).to_vec();
                self.save_text(&mut text, cur)?;
                let c = cur.ok_or_else(|| Throw::new(NO_TAGNAME))?;
                let tag = self.nodes[c].tagname.clone();
                if self.ordered && exp.is_empty() {
                    self.nodes[c].children.push(Child::Text(Vec::new()));
                }
                self.parse_text_data(c, &exp, &tag, true, true)?;
                i = close + 2;
            } else {
                let tag = read_tag_exp(d, i, &u(">"))
                    .ok_or_else(|| Throw::new("Cannot read properties of undefined (reading 'tagName')"))?;
                let mut tag_name = tag.tag_name;
                let mut tag_exp = tag.tag_exp;
                if tag_name == u("#text") {
                    return Err(Throw::new("Invalid tag name: #text"));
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
                        return Err(Throw::new("Maximum nested tags exceeded"));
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
}
