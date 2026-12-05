//! The XML tree cheerio builds in `xmlMode` for Edit Text File's selector mode: htmlparser2 10.1 (tokenizer, parser and
//! domhandler with `withStartIndices` / `withEndIndices`, entities decoded in strict XML mode), and dom-serializer 2.0 in
//! XML mode (`$.xml(el)`) with entities 4.5's `encodeXML`.
//!
//! The tokenizer is ported state by state on UTF-16 units, so `startIndex` / `endIndex` are the ones htmlparser2 reports,
//! quirks included: an element's `endIndex` is the index of the `>` of its closing tag, or of the whitespace after the name
//! in `</a >`; an element closed by the end of input ends at the parser's start index; a text run that is still open at the
//! end of input after a `</` without `>` is cut with a negative start (`slice(-1)`).
//!
//! Text, names and attribute values are Rust strings (a lone surrogate in the source becomes U+FFFD; offsets are unaffected).

const TAB: u16 = 9;
const LF: u16 = 10;
const FF: u16 = 12;
const CR: u16 = 13;
const SPACE: u16 = 32;
const BANG: u16 = 33;
const AMP: u16 = 38;
const SQ: u16 = 39;
const DQ: u16 = 34;
const DASH: u16 = 45;
const SLASH: u16 = 47;
const LT: u16 = 60;
const EQ: u16 = 61;
const GT: u16 = 62;
const QUESTION: u16 = 63;
const LBRACKET: u16 = 91;

fn is_ws(c: u16) -> bool {
    matches!(c, SPACE | LF | TAB | FF | CR)
}

fn is_end_of_tag_section(c: u16) -> bool {
    c == SLASH || c == GT || is_ws(c)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Text,
    BeforeTagName,
    InTagName,
    InSelfClosingTag,
    BeforeClosingTagName,
    InClosingTagName,
    AfterClosingTagName,
    BeforeAttributeName,
    InAttributeName,
    AfterAttributeName,
    BeforeAttributeValue,
    InAttributeValueDq,
    InAttributeValueSq,
    InAttributeValueNq,
    BeforeDeclaration,
    InDeclaration,
    InProcessingInstruction,
    BeforeComment,
    CdataSequence,
    InSpecialComment,
    InCommentLike,
    InEntity,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Document,
    Element,
    Text,
    Comment,
    Cdata,
    /// A processing instruction or declaration (`<?xml ...?>`, `<!DOCTYPE ...>`): rendered as `<` + data + `>`.
    Directive,
}

#[derive(Clone, Debug)]
pub struct DomNode {
    pub kind: Kind,
    /// The tag name of an element.
    pub name: String,
    /// Text, comment or directive data.
    pub data: String,
    /// In the key order of a JavaScript object (array-index keys first, ascending).
    pub attribs: Vec<(String, String)>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
    pub start_index: Option<usize>,
    pub end_index: Option<isize>,
}

impl DomNode {
    fn new(kind: Kind) -> Self {
        DomNode { kind, name: String::new(), data: String::new(), attribs: Vec::new(), children: Vec::new(), parent: None, start_index: None, end_index: None }
    }
}

#[derive(Debug, Default)]
pub struct Dom {
    pub nodes: Vec<DomNode>,
}

impl Dom {
    pub fn document(&self) -> usize {
        0
    }

    pub fn is_tag(&self, id: usize) -> bool {
        self.nodes[id].kind == Kind::Element
    }

    pub fn attrib(&self, id: usize, name: &str) -> Option<&str> {
        self.nodes[id].attribs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    /// `$(element).attr(name, value)`: cheerio assigns `el.attribs[name]`; a new key goes where a JavaScript object puts it.
    pub fn set_attrib(&mut self, id: usize, name: &str, value: &str) {
        let node = &mut self.nodes[id];
        if node.kind != Kind::Element {
            return;
        }
        match node.attribs.iter_mut().find(|(key, _)| key == name) {
            Some(slot) => slot.1 = value.to_string(),
            None => node.attribs.push((name.to_string(), value.to_string())),
        }
        order_js_keys(&mut node.attribs);
    }

    /// domutils `getText`.
    pub fn get_text(&self, id: usize) -> String {
        let node = &self.nodes[id];
        match node.kind {
            Kind::Element if node.name == "br" => "\n".to_string(),
            Kind::Element | Kind::Cdata | Kind::Document => node.children.iter().map(|child| self.get_text(*child)).collect(),
            Kind::Text => node.data.clone(),
            _ => String::new(),
        }
    }

    pub fn parent_element(&self, id: usize) -> Option<usize> {
        self.nodes[id].parent.filter(|parent| self.is_tag(*parent))
    }
}

/// The key order of a JavaScript object: canonical array indices ascending, then the rest in insertion order.
fn order_js_keys(attribs: &mut Vec<(String, String)>) {
    let index_of = |key: &str| -> Option<u64> {
        let number: u64 = key.parse().ok()?;
        (number.to_string() == key && number < 4_294_967_295).then_some(number)
    };
    let (mut numeric, others): (Vec<_>, Vec<_>) = attribs.drain(..).partition(|(key, _)| index_of(key).is_some());
    numeric.sort_by_key(|(key, _)| index_of(key));
    attribs.extend(numeric);
    attribs.extend(others);
}

const CDATA_SEQ: &[u16] = &[0x43, 0x44, 0x41, 0x54, 0x41, 0x5b];
const CDATA_END: &[u16] = &[0x5d, 0x5d, 0x3e];
const COMMENT_END: &[u16] = &[0x2d, 0x2d, 0x3e];

fn code_point_string(cp: u32) -> String {
    char::from_u32(cp).map(String::from).unwrap_or_else(|| "\u{fffd}".to_string())
}

/// entities `replaceCodePoint`.
fn replace_code_point(cp: u64) -> u32 {
    if (0xd800..=0xdfff).contains(&cp) || cp > 0x10ffff {
        return 0xfffd;
    }
    match cp {
        0 => 0xfffd,
        128 => 8364,
        130 => 8218,
        131 => 402,
        132 => 8222,
        133 => 8230,
        134 => 8224,
        135 => 8225,
        136 => 710,
        137 => 8240,
        138 => 352,
        139 => 8249,
        140 => 338,
        142 => 381,
        145 => 8216,
        146 => 8217,
        147 => 8220,
        148 => 8221,
        149 => 8226,
        150 => 8211,
        151 => 8212,
        152 => 732,
        153 => 8482,
        154 => 353,
        155 => 8250,
        156 => 339,
        158 => 382,
        159 => 376,
        other => other as u32,
    }
}

/// Strict XML entity decoding at the `&` at `at` (`buf[at] == '&'`): `(code point, units consumed)` or `None`.
fn decode_entity(buf: &[u16], at: usize) -> Option<(u32, usize)> {
    let start = at + 1;
    if buf.get(start) == Some(&(b'#' as u16)) {
        let mut offset = start + 1;
        let first = *buf.get(offset)?;
        let (hex, mut consumed) = if (first | 0x20) == b'x' as u16 { (true, 3usize) } else { (false, 2usize) };
        if hex {
            offset += 1;
        }
        let digits_start = offset;
        let mut value: u64 = 0;
        loop {
            let unit = *buf.get(offset)?;
            let digit = match unit {
                0x30..=0x39 => Some((unit - 0x30) as u64),
                0x41..=0x46 if hex => Some((unit - 0x41 + 10) as u64),
                0x61..=0x66 if hex => Some((unit - 0x61 + 10) as u64),
                _ => None,
            };
            match digit {
                Some(digit) => {
                    value = value.saturating_mul(if hex { 16 } else { 10 }).saturating_add(digit);
                    offset += 1;
                }
                None => {
                    consumed += offset - digits_start;
                    if consumed <= if hex { 3 } else { 2 } || unit != b';' as u16 {
                        return None;
                    }
                    return Some((replace_code_point(value), consumed + 1));
                }
            }
        }
    }
    for (name, cp) in [("amp;", 38u32), ("lt;", 60), ("gt;", 62), ("quot;", 34), ("apos;", 39)] {
        let units: Vec<u16> = name.encode_utf16().collect();
        if buf.len() >= start + units.len() && buf[start..start + units.len()] == units[..] {
            return Some((cp, 1 + units.len()));
        }
    }
    None
}

struct Builder<'a> {
    buf: &'a [u16],
    dom: Dom,
    tag_stack: Vec<usize>,
    last_node: Option<usize>,
    state: State,
    base_state: State,
    section_start: isize,
    index: usize,
    entity_start: usize,
    sequence: &'static [u16],
    sequence_index: usize,
    // Parser
    start_index: isize,
    end_index: isize,
    open_tag_start: isize,
    tagname: String,
    attribname: String,
    attribvalue: String,
    attribs: Option<Vec<(String, String)>>,
    stack: Vec<String>,
}

impl<'a> Builder<'a> {
    fn slice(&self, start: isize, end: isize) -> String {
        let len = self.buf.len() as isize;
        let clamp = |value: isize| if value < 0 { (len + value).max(0) } else { value.min(len) };
        let (from, to) = (clamp(start), clamp(end));
        if from >= to {
            return String::new();
        }
        String::from_utf16_lossy(&self.buf[from as usize..to as usize])
    }

    fn add_node(&mut self, mut node: DomNode) -> usize {
        let parent = *self.tag_stack.last().unwrap();
        node.start_index = usize::try_from(self.start_index).ok();
        node.end_index = Some(self.end_index);
        node.parent = Some(parent);
        let id = self.dom.nodes.len();
        self.dom.nodes.push(node);
        self.dom.nodes[parent].children.push(id);
        self.last_node = None;
        id
    }

    // ---- DomHandler
    fn dom_text(&mut self, data: &str) {
        if let Some(last) = self.last_node.filter(|last| self.dom.nodes[*last].kind == Kind::Text) {
            self.dom.nodes[last].data.push_str(data);
            self.dom.nodes[last].end_index = Some(self.end_index);
        } else {
            let mut node = DomNode::new(Kind::Text);
            node.data = data.to_string();
            let id = self.add_node(node);
            self.last_node = Some(id);
        }
    }

    // ---- Parser callbacks
    fn ontext(&mut self, start: isize, end: isize) {
        let data = self.slice(start, end);
        self.end_index = end - 1;
        self.dom_text(&data);
        self.start_index = end;
    }

    fn ontextentity(&mut self, cp: u32, end: isize) {
        self.end_index = end - 1;
        self.dom_text(&code_point_string(cp));
        self.start_index = end;
    }

    fn onopentagname(&mut self, start: isize, end: isize) {
        self.end_index = end;
        let name = self.slice(start, end);
        self.open_tag_start = self.start_index;
        self.tagname = name.clone();
        self.stack.insert(0, name);
        self.attribs = Some(Vec::new());
    }

    fn end_open_tag(&mut self) {
        self.start_index = self.open_tag_start;
        if let Some(mut attribs) = self.attribs.take() {
            order_js_keys(&mut attribs);
            let mut node = DomNode::new(Kind::Element);
            node.name = self.tagname.clone();
            node.attribs = attribs;
            let id = self.add_node(node);
            self.tag_stack.push(id);
        }
        self.tagname.clear();
    }

    fn onopentagend(&mut self, end: isize) {
        self.end_index = end;
        self.end_open_tag();
        self.start_index = end + 1;
    }

    fn dom_close_tag(&mut self) {
        self.last_node = None;
        if let Some(id) = self.tag_stack.pop() {
            self.dom.nodes[id].end_index = Some(self.end_index);
        }
    }

    fn onclosetag(&mut self, start: isize, end: isize) {
        self.end_index = end;
        let name = self.slice(start, end);
        if let Some(pos) = self.stack.iter().position(|open| *open == name) {
            for _ in 0..=pos {
                self.stack.remove(0);
                self.dom_close_tag();
            }
        }
        self.start_index = end + 1;
    }

    fn onselfclosingtag(&mut self, end: isize) {
        self.end_index = end;
        let name = self.tagname.clone();
        self.end_open_tag();
        if self.stack.first() == Some(&name) {
            self.dom_close_tag();
            self.stack.remove(0);
        }
        self.start_index = end + 1;
    }

    fn onattribname(&mut self, start: isize, end: isize) {
        self.start_index = start;
        self.attribname = self.slice(start, end);
    }

    fn onattribdata(&mut self, start: isize, end: isize) {
        let data = self.slice(start, end);
        self.attribvalue.push_str(&data);
    }

    fn onattribend(&mut self, end: isize) {
        self.end_index = end;
        if let Some(attribs) = self.attribs.as_mut() {
            if !attribs.iter().any(|(key, _)| *key == self.attribname) {
                attribs.push((self.attribname.clone(), self.attribvalue.clone()));
            }
        }
        self.attribvalue.clear();
    }

    fn instruction(&mut self, prefix: char, start: isize, end: isize) {
        self.end_index = end;
        let value = self.slice(start, end);
        let name_end = value.char_indices().find(|(_, c)| *c == '/' || crate::js_coerce::is_trim_char(*c)).map_or(value.len(), |(at, _)| at);
        let mut node = DomNode::new(Kind::Directive);
        node.name = format!("{prefix}{}", &value[..name_end]);
        node.data = format!("{prefix}{value}");
        self.add_node(node);
        self.start_index = end + 1;
    }

    fn oncomment(&mut self, start: isize, end: isize, offset: isize) {
        self.end_index = end;
        let data = self.slice(start, end - offset);
        if let Some(last) = self.last_node.filter(|last| self.dom.nodes[*last].kind == Kind::Comment) {
            self.dom.nodes[last].data.push_str(&data);
        } else {
            let mut node = DomNode::new(Kind::Comment);
            node.data = data;
            let id = self.add_node(node);
            self.last_node = Some(id);
        }
        self.last_node = None;
        self.start_index = end + 1;
    }

    fn oncdata(&mut self, start: isize, end: isize, offset: isize) {
        self.end_index = end;
        let value = self.slice(start, end - offset);
        let cdata = self.add_node(DomNode::new(Kind::Cdata));
        let mut text = DomNode::new(Kind::Text);
        text.parent = Some(cdata);
        text.data = value;
        let id = self.dom.nodes.len();
        self.dom.nodes.push(text);
        self.dom.nodes[cdata].children.push(id);
        self.last_node = None;
        self.start_index = end + 1;
    }

    fn onend_parser(&mut self) {
        self.end_index = self.start_index;
        let count = self.stack.len();
        for _ in 0..count {
            self.dom_close_tag();
        }
    }

    // ---- Tokenizer
    fn fast_forward_to(&mut self, c: u16) -> bool {
        loop {
            self.index += 1;
            if self.index >= self.buf.len() {
                break;
            }
            if self.buf[self.index] == c {
                return true;
            }
        }
        self.index = self.buf.len().saturating_sub(1);
        false
    }

    fn idx(&self) -> isize {
        self.index as isize
    }

    fn state_text(&mut self, c: u16) {
        if c == LT {
            if self.idx() > self.section_start {
                self.ontext(self.section_start, self.idx());
            }
            self.state = State::BeforeTagName;
            self.section_start = self.idx();
        } else if c == AMP {
            self.start_entity();
        }
    }

    fn state_cdata_sequence(&mut self, c: u16) {
        if c == CDATA_SEQ[self.sequence_index] {
            self.sequence_index += 1;
            if self.sequence_index == CDATA_SEQ.len() {
                self.state = State::InCommentLike;
                self.sequence = CDATA_END;
                self.sequence_index = 0;
                self.section_start = self.idx() + 1;
            }
        } else {
            self.sequence_index = 0;
            self.state = State::InDeclaration;
            self.state_in_declaration(c);
        }
    }

    fn state_in_comment_like(&mut self, c: u16) {
        if c == self.sequence[self.sequence_index] {
            self.sequence_index += 1;
            if self.sequence_index == self.sequence.len() {
                if self.sequence == CDATA_END {
                    self.oncdata(self.section_start, self.idx(), 2);
                } else {
                    self.oncomment(self.section_start, self.idx(), 2);
                }
                self.sequence_index = 0;
                self.section_start = self.idx() + 1;
                self.state = State::Text;
            }
        } else if self.sequence_index == 0 {
            if self.fast_forward_to(self.sequence[0]) {
                self.sequence_index = 1;
            }
        } else if c != self.sequence[self.sequence_index - 1] {
            self.sequence_index = 0;
        }
    }

    fn state_before_tag_name(&mut self, c: u16) {
        if c == BANG {
            self.state = State::BeforeDeclaration;
            self.section_start = self.idx() + 1;
        } else if c == QUESTION {
            self.state = State::InProcessingInstruction;
            self.section_start = self.idx() + 1;
        } else if !is_end_of_tag_section(c) {
            self.section_start = self.idx();
            self.state = State::InTagName;
        } else if c == SLASH {
            self.state = State::BeforeClosingTagName;
        } else {
            self.state = State::Text;
            self.state_text(c);
        }
    }

    fn state_in_tag_name(&mut self, c: u16) {
        if is_end_of_tag_section(c) {
            self.onopentagname(self.section_start, self.idx());
            self.section_start = -1;
            self.state = State::BeforeAttributeName;
            self.state_before_attribute_name(c);
        }
    }

    fn state_before_closing_tag_name(&mut self, c: u16) {
        if is_ws(c) {
        } else if c == GT {
            self.state = State::Text;
        } else {
            self.state = if !is_end_of_tag_section(c) { State::InClosingTagName } else { State::InSpecialComment };
            self.section_start = self.idx();
        }
    }

    fn state_in_closing_tag_name(&mut self, c: u16) {
        if c == GT || is_ws(c) {
            self.onclosetag(self.section_start, self.idx());
            self.section_start = -1;
            self.state = State::AfterClosingTagName;
            self.state_after_closing_tag_name(c);
        }
    }

    fn state_after_closing_tag_name(&mut self, c: u16) {
        if c == GT || self.fast_forward_to(GT) {
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        }
    }

    fn state_before_attribute_name(&mut self, c: u16) {
        if c == GT {
            self.onopentagend(self.idx());
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        } else if c == SLASH {
            self.state = State::InSelfClosingTag;
        } else if !is_ws(c) {
            self.state = State::InAttributeName;
            self.section_start = self.idx();
        }
    }

    fn state_in_self_closing_tag(&mut self, c: u16) {
        if c == GT {
            self.onselfclosingtag(self.idx());
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        } else if !is_ws(c) {
            self.state = State::BeforeAttributeName;
            self.state_before_attribute_name(c);
        }
    }

    fn state_in_attribute_name(&mut self, c: u16) {
        if c == EQ || is_end_of_tag_section(c) {
            self.onattribname(self.section_start, self.idx());
            self.section_start = self.idx();
            self.state = State::AfterAttributeName;
            self.state_after_attribute_name(c);
        }
    }

    fn state_after_attribute_name(&mut self, c: u16) {
        if c == EQ {
            self.state = State::BeforeAttributeValue;
        } else if c == SLASH || c == GT {
            self.onattribend(self.section_start);
            self.section_start = -1;
            self.state = State::BeforeAttributeName;
            self.state_before_attribute_name(c);
        } else if !is_ws(c) {
            self.onattribend(self.section_start);
            self.state = State::InAttributeName;
            self.section_start = self.idx();
        }
    }

    fn state_before_attribute_value(&mut self, c: u16) {
        if c == DQ {
            self.state = State::InAttributeValueDq;
            self.section_start = self.idx() + 1;
        } else if c == SQ {
            self.state = State::InAttributeValueSq;
            self.section_start = self.idx() + 1;
        } else if !is_ws(c) {
            self.section_start = self.idx();
            self.state = State::InAttributeValueNq;
            self.state_in_attribute_value_nq(c);
        }
    }

    fn handle_in_attribute_value(&mut self, c: u16, quote: u16) {
        if c == quote {
            self.onattribdata(self.section_start, self.idx());
            self.section_start = -1;
            self.onattribend(self.idx() + 1);
            self.state = State::BeforeAttributeName;
        } else if c == AMP {
            self.start_entity();
        }
    }

    fn state_in_attribute_value_nq(&mut self, c: u16) {
        if is_ws(c) || c == GT {
            self.onattribdata(self.section_start, self.idx());
            self.section_start = -1;
            self.onattribend(self.idx());
            self.state = State::BeforeAttributeName;
            self.state_before_attribute_name(c);
        } else if c == AMP {
            self.start_entity();
        }
    }

    fn state_before_declaration(&mut self, c: u16) {
        if c == LBRACKET {
            self.state = State::CdataSequence;
            self.sequence_index = 0;
        } else {
            self.state = if c == DASH { State::BeforeComment } else { State::InDeclaration };
        }
    }

    fn state_in_declaration(&mut self, c: u16) {
        if c == GT || self.fast_forward_to(GT) {
            self.instruction('!', self.section_start, self.idx());
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        }
    }

    fn state_in_processing_instruction(&mut self, c: u16) {
        if c == GT || self.fast_forward_to(GT) {
            self.instruction('?', self.section_start, self.idx());
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        }
    }

    fn state_before_comment(&mut self, c: u16) {
        if c == DASH {
            self.state = State::InCommentLike;
            self.sequence = COMMENT_END;
            self.sequence_index = 2;
            self.section_start = self.idx() + 1;
        } else {
            self.state = State::InDeclaration;
        }
    }

    fn state_in_special_comment(&mut self, c: u16) {
        if c == GT || self.fast_forward_to(GT) {
            self.oncomment(self.section_start, self.idx(), 0);
            self.state = State::Text;
            self.section_start = self.idx() + 1;
        }
    }

    fn start_entity(&mut self) {
        self.base_state = self.state;
        self.state = State::InEntity;
        self.entity_start = self.index;
    }

    fn state_in_entity(&mut self) {
        // Called with `index` one past the `&`.
        match decode_entity(self.buf, self.entity_start) {
            Some((cp, consumed)) => {
                self.state = self.base_state;
                let in_text = self.base_state == State::Text;
                let entity_start = self.entity_start as isize;
                if in_text {
                    if self.section_start < entity_start {
                        self.ontext(self.section_start, entity_start);
                    }
                    self.section_start = entity_start + consumed as isize;
                    self.index = (self.section_start - 1) as usize;
                    self.ontextentity(cp, self.section_start);
                } else {
                    if self.section_start < entity_start {
                        self.onattribdata(self.section_start, entity_start);
                    }
                    self.section_start = entity_start + consumed as isize;
                    self.index = (self.section_start - 1) as usize;
                    self.attribvalue.push_str(&code_point_string(cp));
                }
            }
            None => {
                self.state = self.base_state;
                self.index -= 1;
            }
        }
    }

    fn cleanup(&mut self) {
        if self.section_start != self.idx() {
            if self.state == State::Text {
                self.ontext(self.section_start, self.idx());
                self.section_start = self.idx();
            } else if matches!(self.state, State::InAttributeValueDq | State::InAttributeValueSq | State::InAttributeValueNq) {
                self.onattribdata(self.section_start, self.idx());
                self.section_start = self.idx();
            }
        }
    }

    fn run(&mut self) {
        while self.index < self.buf.len() {
            let c = self.buf[self.index];
            match self.state {
                State::Text => self.state_text(c),
                State::InAttributeValueDq => self.handle_in_attribute_value(c, DQ),
                State::InAttributeValueSq => self.handle_in_attribute_value(c, SQ),
                State::InAttributeValueNq => self.state_in_attribute_value_nq(c),
                State::CdataSequence => self.state_cdata_sequence(c),
                State::InAttributeName => self.state_in_attribute_name(c),
                State::InCommentLike => self.state_in_comment_like(c),
                State::InSpecialComment => self.state_in_special_comment(c),
                State::BeforeAttributeName => self.state_before_attribute_name(c),
                State::InTagName => self.state_in_tag_name(c),
                State::InClosingTagName => self.state_in_closing_tag_name(c),
                State::BeforeTagName => self.state_before_tag_name(c),
                State::AfterAttributeName => self.state_after_attribute_name(c),
                State::BeforeAttributeValue => self.state_before_attribute_value(c),
                State::BeforeClosingTagName => self.state_before_closing_tag_name(c),
                State::AfterClosingTagName => self.state_after_closing_tag_name(c),
                State::InSelfClosingTag => self.state_in_self_closing_tag(c),
                State::InDeclaration => self.state_in_declaration(c),
                State::BeforeDeclaration => self.state_before_declaration(c),
                State::BeforeComment => self.state_before_comment(c),
                State::InProcessingInstruction => self.state_in_processing_instruction(c),
                State::InEntity => self.state_in_entity(),
            }
            self.index += 1;
        }
        self.cleanup();
        // finish(): an entity left open at the end is not decoded in strict mode.
        if self.state == State::InEntity {
            self.state = self.base_state;
        }
        let end = self.buf.len() as isize;
        if self.section_start < end {
            match self.state {
                State::InCommentLike => {
                    if self.sequence == CDATA_END {
                        self.oncdata(self.section_start, end, 0);
                    } else {
                        self.oncomment(self.section_start, end, 0);
                    }
                }
                State::InTagName
                | State::BeforeAttributeName
                | State::BeforeAttributeValue
                | State::AfterAttributeName
                | State::InAttributeName
                | State::InAttributeValueSq
                | State::InAttributeValueDq
                | State::InAttributeValueNq
                | State::InClosingTagName => {}
                _ => self.ontext(self.section_start, end),
            }
        }
        self.onend_parser();
    }
}

/// `parseDocument(text, { xmlMode: true, withStartIndices: true, withEndIndices: true })`.
pub fn parse_document(buf: &[u16]) -> Dom {
    let mut dom = Dom::default();
    dom.nodes.push(DomNode::new(Kind::Document));
    let mut builder = Builder {
        buf,
        dom,
        tag_stack: vec![0],
        last_node: None,
        state: State::Text,
        base_state: State::Text,
        section_start: 0,
        index: 0,
        entity_start: 0,
        sequence: CDATA_END,
        sequence_index: 0,
        start_index: 0,
        end_index: 0,
        open_tag_start: 0,
        tagname: String::new(),
        attribname: String::new(),
        attribvalue: String::new(),
        attribs: None,
        stack: Vec::new(),
    };
    builder.run();
    builder.dom
}

// ---------------------------------------------------------------------------------------------------------------
// dom-serializer (XML mode) with entities' encodeXML

/// entities `encodeXML`: `& < > " '` by name, `$` and everything from U+0080 as `&#x..;` (astral pairs as one code point).
pub fn encode_xml(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("&quot;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&apos;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '$' => out.push_str("&#x24;"),
            c if (c as u32) >= 0x80 => out.push_str(&format!("&#x{:x};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn render(dom: &Dom, id: usize) -> String {
    let node = &dom.nodes[id];
    match node.kind {
        Kind::Document => node.children.iter().map(|child| render(dom, *child)).collect(),
        Kind::Directive => format!("<{}>", node.data),
        Kind::Comment => format!("<!--{}-->", node.data),
        Kind::Cdata => format!("<![CDATA[{}]]>", node.children.first().map(|child| dom.nodes[*child].data.as_str()).unwrap_or("")),
        Kind::Text => encode_xml(&node.data),
        Kind::Element => {
            let mut tag = format!("<{}", node.name);
            let attribs: Vec<String> = node.attribs.iter().map(|(key, value)| format!("{key}=\"{}\"", encode_xml(value))).collect();
            if !attribs.is_empty() {
                tag.push(' ');
                tag.push_str(&attribs.join(" "));
            }
            if node.children.is_empty() {
                tag.push_str("/>");
            } else {
                tag.push('>');
                for child in &node.children {
                    tag.push_str(&render(dom, *child));
                }
                tag.push_str(&format!("</{}>", node.name));
            }
            tag
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn indices_and_decoding() {
        let dom = parse_document(&units("<a x=\"1&amp;2\"><b/>t&lt;&foo;</a >"));
        let a = dom.nodes[0].children[0];
        assert_eq!(dom.attrib(a, "x"), Some("1&2"));
        assert_eq!((dom.nodes[a].start_index, dom.nodes[a].end_index), (Some(0), Some(32)));
        assert_eq!(dom.get_text(a), "t<&foo;");
        assert_eq!(render(&dom, a), "<a x=\"1&amp;2\"><b/>t&lt;&amp;foo;</a>");
    }
}

#[cfg(test)]
mod battery {
    use super::*;
    use crate::json::Json;
    use crate::nodes::cssselect::{has_positional_pseudo, select};

    /// Real cheerio 1.2 (`xmlMode`, start and end indices): per document and selector, the matched elements' indices and
    /// their `$.xml()` after `attr("mark", ...)`, or the error message.
    const BATTERY: &str = include_str!("xmldom_battery.json");

    #[test]
    fn selection_ranges_and_serialization_match_cheerio() {
        let battery = Json::parse(BATTERY).unwrap();
        let docs: Vec<&str> = battery.get("docs").and_then(Json::as_arr).unwrap().iter().map(|doc| doc.as_str().unwrap()).collect();
        let selectors: Vec<&str> = battery.get("selectors").and_then(Json::as_arr).unwrap().iter().map(|sel| sel.as_str().unwrap()).collect();
        let mut failures: Vec<String> = Vec::new();
        let mut compared = 0;
        for result in battery.get("results").and_then(Json::as_arr).unwrap() {
            let parts = result.as_arr().unwrap();
            let doc = docs[crate::js_coerce::to_number(parts.first()) as usize];
            let selector = selectors[crate::js_coerce::to_number(parts.get(1)) as usize];
            if has_positional_pseudo(selector) {
                continue;
            }
            compared += 1;
            let mut dom = parse_document(&doc.encode_utf16().collect::<Vec<_>>());
            // cheerio treats a selector that looks like markup as markup.
            let is_html = {
                let units: Vec<u16> = selector.encode_utf16().collect();
                units.iter().position(|c| *c == 60).is_some_and(|at| {
                    at + 3 <= units.len() && (matches!(units[at + 1], 0x61..=0x7a | 0x41..=0x5a | 0x21)) && units[at + 2..].contains(&62)
                })
            };
            if is_html {
                continue;
            }
            let outcome = select(&dom, selector);
            match (parts.get(2), &outcome) {
                (Some(Json::Str(expected)), Err(message)) => {
                    // The message is JavaScript text; the engine's wording is compared for the css-what and css-select errors.
                    if expected != message && !expected.starts_with("Cannot read") {
                        failures.push(format!("{doc:?} {selector:?}: error {message:?} != {expected:?}"));
                    }
                }
                (Some(Json::Str(expected)), Ok(found)) => failures.push(format!("{doc:?} {selector:?}: found {} but cheerio threw {expected:?}", found.len())),
                (Some(Json::Arr(expected)), Ok(found)) => {
                    let actual: Vec<(Option<usize>, Option<isize>)> = found.iter().map(|id| (dom.nodes[*id].start_index, dom.nodes[*id].end_index)).collect();
                    let wanted: Vec<(Option<usize>, Option<isize>)> = expected
                        .iter()
                        .map(|range| {
                            let parts = range.as_arr().unwrap();
                            let number = |at: usize| match parts.get(at) {
                                Some(Json::Null) | None => None,
                                other => Some(crate::js_coerce::to_number(other) as isize),
                            };
                            (number(0).map(|n| n as usize), number(1))
                        })
                        .collect();
                    if actual != wanted {
                        failures.push(format!("{doc:?} {selector:?}: {actual:?} != {wanted:?}"));
                        continue;
                    }
                    let wanted_xml: Vec<&str> = parts.get(3).and_then(Json::as_arr).unwrap().iter().map(|xml| xml.as_str().unwrap()).collect();
                    let rendered: Vec<String> = found
                        .iter()
                        .map(|id| {
                            dom.set_attrib(*id, "mark", "a \"q\" & <odd> 'v' é $ 😀");
                            render(&dom, *id)
                        })
                        .collect();
                    if rendered != wanted_xml {
                        failures.push(format!("{doc:?} {selector:?}: xml {rendered:?} != {wanted_xml:?}"));
                    }
                }
                (_, Err(message)) => failures.push(format!("{doc:?} {selector:?}: error {message:?} but cheerio found elements")),
                _ => {}
            }
        }
        assert!(compared > 4000);
        assert!(failures.is_empty(), "{} differences (of {compared}):\n{}", failures.len(), failures.iter().take(60).cloned().collect::<Vec<_>>().join("\n"));
    }
}
