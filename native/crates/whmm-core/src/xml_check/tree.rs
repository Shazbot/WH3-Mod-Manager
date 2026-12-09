//! The result tree of `XMLParser.parse` (fast-xml-parser 4.5.7, `preserveOrder: false`) and `node2json.compress`, which
//! shapes the parser's node list into it.
//!
//! Number and boolean coercion of tag text (`parseTagValue: true`, strnum) is NOT implemented: the vmd catalog is the only
//! consumer that parses with it, and it reads attributes (always strings, `parseAttributeValue: false`) and only asks
//! whether a node is an object, which a coerced scalar is not either. The one observable difference would be text
//! fragments joined after a coerced first fragment (`"007"` then `"x"` gives `"7x"`), which no consumer reads.

/// A child of a parser node, in document order.
pub(super) enum Child {
    Text(Vec<u16>),
    Node(usize),
}

/// A parser node (`xmlNode`): tag name, children and attributes (names without the prefix).
pub(super) struct TNode {
    pub tagname: Vec<u16>,
    pub children: Vec<Child>,
    pub attrs: Vec<(Vec<u16>, Vec<u16>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum XmlValue {
    Str(String),
    Array(Vec<XmlValue>),
    Object(XmlObject),
}

/// A JavaScript plain object: keys in `Object.keys` order, which lists array-index keys (`"0"`, `"12"`) first in
/// ascending order, then the other keys in insertion order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XmlObject {
    entries: Vec<(String, XmlValue)>,
}

fn array_index(key: &str) -> Option<u32> {
    let canonical = key == "0" || (!key.starts_with('0') && !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()));
    canonical.then(|| key.parse::<u64>().ok()).flatten().filter(|&n| n < u32::MAX as u64).map(|n| n as u32)
}

impl XmlObject {
    pub fn get(&self, key: &str) -> Option<&XmlValue> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entries in `Object.entries` order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &XmlValue)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// `obj[key] = value`: an existing key keeps its position.
    pub fn set(&mut self, key: String, value: XmlValue) {
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
            return;
        }
        match array_index(&key) {
            Some(n) => {
                let at = self
                    .entries
                    .iter()
                    .position(|(k, _)| array_index(k).is_none_or(|m| m > n))
                    .unwrap_or(self.entries.len());
                self.entries.insert(at, (key, value));
            }
            None => self.entries.push((key, value)),
        }
    }

    fn get_mut(&mut self, key: &str) -> Option<&mut XmlValue> {
        self.entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

fn s(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// `compress(node.children)` of node `id`, with `#text` as the text node name and `@_` as the attribute prefix.
pub(super) fn compress(nodes: &[TNode], id: usize, is_array: &dyn Fn(&str) -> bool) -> XmlValue {
    XmlValue::Object(compress_obj(nodes, id, is_array))
}

fn compress_obj(nodes: &[TNode], id: usize, is_array: &dyn Fn(&str) -> bool) -> XmlObject {
    let mut out = XmlObject::default();
    // `text` of node2json: a string, or the (empty) child array of a self-closing `<#text/>` tag, which is the one
    // way a tag can carry the text node's name (`</#text>` and `<#text>` throw in the parser).
    enum Text {
        None,
        Str(Vec<u16>),
        EmptyArray,
    }
    let mut text = Text::None;
    for child in &nodes[id].children {
        match child {
            Child::Text(t) => match &mut text {
                Text::Str(acc) => acc.extend_from_slice(t),
                other => *other = Text::Str(t.clone()),
            },
            Child::Node(c) if nodes[*c].tagname == "#text".encode_utf16().collect::<Vec<u16>>() => {
                text = match text {
                    Text::None => Text::EmptyArray,
                    Text::Str(acc) => Text::Str(acc),
                    Text::EmptyArray => Text::Str(Vec::new()),
                };
            }
            Child::Node(c) => {
                let node = &nodes[*c];
                let property = s(&node.tagname);
                let mut val = compress_obj(nodes, *c, is_array);
                let value = if !node.attrs.is_empty() {
                    for (name, value) in &node.attrs {
                        let key = format!("@_{}", s(name));
                        let v = XmlValue::Str(s(value));
                        let v = if is_array(&key) { XmlValue::Array(vec![v]) } else { v };
                        val.set(key, v);
                    }
                    XmlValue::Object(val)
                } else if val.len() == 1 && val.get("#text").is_some() {
                    val.entries.remove(0).1
                } else if val.is_empty() {
                    XmlValue::Str(String::new())
                } else {
                    XmlValue::Object(val)
                };
                match out.get_mut(&property) {
                    Some(existing) => {
                        if !matches!(existing, XmlValue::Array(_)) {
                            let first = std::mem::replace(existing, XmlValue::Array(Vec::new()));
                            *existing = XmlValue::Array(vec![first]);
                        }
                        if let XmlValue::Array(items) = existing {
                            items.push(value);
                        }
                    }
                    None => {
                        let value = if is_array(&property) { XmlValue::Array(vec![value]) } else { value };
                        out.set(property, value);
                    }
                }
            }
        }
    }
    match text {
        Text::Str(t) if !t.is_empty() => out.set("#text".to_string(), XmlValue::Str(s(&t))),
        Text::EmptyArray => out.set("#text".to_string(), XmlValue::Array(Vec::new())),
        _ => {}
    }
    out
}
