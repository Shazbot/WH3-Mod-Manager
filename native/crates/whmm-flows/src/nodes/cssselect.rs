//! `$(selector)` of cheerio 1.2 on an XML document (`xmlMode`): css-what 6.2 (parser), css-select 5.2 (compiler) and
//! nth-check 2.1, over the tree of `xmldom`. Names and attribute values are compared as they are (XML mode keeps case).
//!
//! `select` follows cheerio-select: a selector with one of the positional pseudos (`:first`, `:last`, `:eq`, `:nth`, `:gt`,
//! `:lt`, `:even`, `:odd`) is split around it and the pseudo is applied to the matched set.
//!
//! Compilation errors carry css-what's and css-select's wording (they are JavaScript `Error` messages).
use std::cell::Cell;
use std::rc::Rc;

use whmm_core::js::lower;

use crate::js_coerce::is_trim_char;
use crate::nodes::xmldom::Dom;

type Res<T> = Result<T, String>;

// ---------------------------------------------------------------------------------------------------------------
// css-what

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Exists,
    Equals,
    Not,
    Start,
    End,
    Any,
    Hyphen,
    Element,
}

#[derive(Clone, Debug)]
pub enum Data {
    None,
    Text(String),
    Selectors(Vec<Vec<Sel>>),
}

#[derive(Clone, Debug)]
pub enum Sel {
    Universal { namespace: Option<String> },
    Tag { name: String, namespace: Option<String> },
    Attribute { name: String, action: Action, value: String, namespace: Option<String>, ignore_case: Option<bool> },
    Pseudo { name: String, data: Data },
    PseudoElement,
    Descendant,
    FlexibleDescendant,
    Child,
    Parent,
    Sibling,
    Adjacent,
    ColumnCombinator,
}

impl Sel {
    /// css-what `isTraversal` plus css-select's `_flexibleDescendant`.
    fn is_traversal(&self) -> bool {
        matches!(self, Sel::Descendant | Sel::FlexibleDescendant | Sel::Child | Sel::Parent | Sel::Sibling | Sel::Adjacent | Sel::ColumnCombinator)
    }

    /// css-select `sort.js` `isTraversal`: whatever has no procedure.
    fn is_sort_traversal(&self) -> bool {
        !matches!(self, Sel::Universal { .. } | Sel::Tag { .. } | Sel::Attribute { .. } | Sel::Pseudo { .. })
    }
}

fn u(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn s(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn is_ws(c: u16) -> bool {
    matches!(c, 32 | 9 | 10 | 12 | 13)
}

fn is_quote(c: u16) -> bool {
    c == 39 || c == 34
}

fn is_js_space(c: u16) -> bool {
    char::from_u32(c as u32).is_some_and(is_trim_char)
}

fn is_hex_lower(c: u16) -> bool {
    matches!(c, 0x30..=0x39 | 0x61..=0x66)
}

fn is_hex_any(c: u16) -> bool {
    matches!(c, 0x30..=0x39 | 0x61..=0x66 | 0x41..=0x46)
}

/// One `(?:\\(?:[\da-f]{1,6}\s?|.)|[\w\-°-￿])` step of css-what's `reName`; the units it takes.
fn name_step(text: &[u16], at: usize) -> usize {
    let Some(&c) = text.get(at) else { return 0 };
    if c == 92 {
        let mut hex = 0;
        while hex < 6 && text.get(at + 1 + hex).is_some_and(|c| is_hex_lower(*c)) {
            hex += 1;
        }
        if hex > 0 {
            let space = text.get(at + 1 + hex).is_some_and(|c| is_js_space(*c)) as usize;
            return 1 + hex + space;
        }
        return match text.get(at + 1) {
            Some(&next) if !matches!(next, 10 | 13 | 0x2028 | 0x2029) => 2,
            _ => 0,
        };
    }
    let word = matches!(c, 0x30..=0x39 | 0x41..=0x5a | 0x61..=0x7a | 95 | 45) || c >= 0xb0;
    word as usize
}

/// css-what's `reName` on `text` (from its start): the length of the match.
fn match_name(text: &[u16]) -> Option<usize> {
    let run = |from: usize| -> usize {
        let mut at = from;
        loop {
            let step = name_step(text, at);
            if step == 0 {
                return at - from;
            }
            at += step;
        }
    };
    if text.first().is_some_and(|c| *c != 92 && *c != 35) {
        let rest = run(1);
        if rest > 0 {
            return Some(1 + rest);
        }
    }
    let length = run(0);
    (length > 0).then_some(length)
}

/// css-what `unescapeCSS`.
fn unescape_css(text: &[u16]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if text[at] != 92 || at + 1 >= text.len() {
            out.push(text[at]);
            at += 1;
            continue;
        }
        let mut hex = 0;
        while hex < 6 && text.get(at + 1 + hex).is_some_and(|c| is_hex_any(*c)) {
            hex += 1;
        }
        if hex > 0 {
            let value = u32::from_str_radix(&s(&text[at + 1..at + 1 + hex]), 16).unwrap_or(0);
            let mut consumed = 1 + hex;
            if text.get(at + consumed).is_some_and(|c| is_js_space(*c)) {
                consumed += 1;
            }
            let high = value as i64 - 0x10000;
            if high < 0 {
                out.push(value as u16);
            } else {
                out.push(((high >> 10) as u16) | 0xd800);
                out.push(((high & 0x3ff) as u16) | 0xdc00);
            }
            at += consumed;
        } else {
            // `(\s)` or `.`: the escaped unit itself.
            out.push(text[at + 1]);
            at += 2;
        }
    }
    out
}

const UNPACK: &[&str] = &["has", "not", "matches", "is", "where", "host", "host-context"];

struct Parser<'a> {
    text: &'a [u16],
    index: usize,
}

impl Parser<'_> {
    fn at(&self, index: usize) -> u16 {
        self.text.get(index).copied().unwrap_or(0xffff)
    }

    fn get_name(&mut self, offset: usize) -> Res<Vec<u16>> {
        let from = (self.index + offset).min(self.text.len());
        let Some(length) = match_name(&self.text[from..]) else {
            return Err(format!("Expected name, found {}", s(&self.text[self.index.min(self.text.len())..])));
        };
        let name = unescape_css(&self.text[from..from + length]);
        self.index += offset + length;
        Ok(name)
    }

    fn strip_whitespace(&mut self, offset: usize) {
        self.index += offset;
        while self.index < self.text.len() && is_ws(self.text[self.index]) {
            self.index += 1;
        }
    }

    fn is_escaped(&self, pos: usize) -> bool {
        let mut slashes = 0;
        let mut at = pos;
        while at > 0 && self.text.get(at - 1) == Some(&92) {
            slashes += 1;
            at -= 1;
        }
        slashes & 1 == 1
    }

    fn read_value_with_parenthesis(&mut self) -> Res<Vec<u16>> {
        self.index += 1;
        let start = self.index;
        let mut counter = 1;
        while counter > 0 && self.index < self.text.len() {
            if self.text[self.index] == 40 && !self.is_escaped(self.index) {
                counter += 1;
            } else if self.text[self.index] == 41 && !self.is_escaped(self.index) {
                counter -= 1;
            }
            self.index += 1;
        }
        if counter > 0 {
            return Err("Parenthesis not matched".to_string());
        }
        Ok(unescape_css(&self.text[start..self.index - 1]))
    }
}

fn ensure_not_traversal(tokens: &[Sel]) -> Res<()> {
    if tokens.last().is_some_and(Sel::is_traversal) {
        return Err("Did not expect successive traversals.".to_string());
    }
    Ok(())
}

fn add_traversal(tokens: &mut Vec<Sel>, token: Sel) -> Res<()> {
    if matches!(tokens.last(), Some(Sel::Descendant)) {
        *tokens.last_mut().unwrap() = token;
        return Ok(());
    }
    ensure_not_traversal(tokens)?;
    tokens.push(token);
    Ok(())
}

fn finalize_subselector(subselects: &mut Vec<Vec<Sel>>, tokens: &mut Vec<Sel>) -> Res<()> {
    if matches!(tokens.last(), Some(Sel::Descendant)) {
        tokens.pop();
    }
    if tokens.is_empty() {
        return Err("Empty sub-selector".to_string());
    }
    subselects.push(std::mem::take(tokens));
    Ok(())
}

/// css-what `parseSelector`: returns the index where it stopped.
fn parse_selector(subselects: &mut Vec<Vec<Sel>>, text: &[u16], start: usize) -> Res<usize> {
    let mut p = Parser { text, index: start };
    let mut tokens: Vec<Sel> = Vec::new();
    p.strip_whitespace(0);
    if text.len() == p.index {
        return Ok(p.index);
    }
    'main: while p.index < text.len() {
        let first = text[p.index];
        match first {
            32 | 9 | 10 | 12 | 13 => {
                if tokens.is_empty() || !matches!(tokens[0], Sel::Descendant) {
                    ensure_not_traversal(&tokens)?;
                    tokens.push(Sel::Descendant);
                }
                p.strip_whitespace(1);
            }
            62 => {
                add_traversal(&mut tokens, Sel::Child)?;
                p.strip_whitespace(1);
            }
            60 => {
                add_traversal(&mut tokens, Sel::Parent)?;
                p.strip_whitespace(1);
            }
            126 => {
                add_traversal(&mut tokens, Sel::Sibling)?;
                p.strip_whitespace(1);
            }
            43 => {
                add_traversal(&mut tokens, Sel::Adjacent)?;
                p.strip_whitespace(1);
            }
            46 | 35 => {
                let (name, action) = if first == 46 { ("class", Action::Element) } else { ("id", Action::Equals) };
                let value = s(&p.get_name(1)?);
                tokens.push(Sel::Attribute { name: name.to_string(), action, value, namespace: None, ignore_case: None });
            }
            91 => {
                p.strip_whitespace(1);
                let mut namespace = None;
                let mut name;
                if p.at(p.index) == 124 {
                    name = s(&p.get_name(1)?);
                } else if text[p.index..].starts_with(&u("*|")[..]) {
                    namespace = Some("*".to_string());
                    name = s(&p.get_name(2)?);
                } else {
                    name = s(&p.get_name(0)?);
                    if p.at(p.index) == 124 && p.at(p.index + 1) != 61 {
                        namespace = Some(name);
                        name = s(&p.get_name(1)?);
                    }
                }
                p.strip_whitespace(0);
                let mut action = Action::Exists;
                let possible = match p.at(p.index) {
                    126 => Some(Action::Element),
                    94 => Some(Action::Start),
                    36 => Some(Action::End),
                    42 => Some(Action::Any),
                    33 => Some(Action::Not),
                    124 => Some(Action::Hyphen),
                    _ => None,
                };
                if let Some(found) = possible {
                    action = found;
                    if p.at(p.index + 1) != 61 {
                        return Err("Expected `=`".to_string());
                    }
                    p.strip_whitespace(2);
                } else if p.at(p.index) == 61 {
                    action = Action::Equals;
                    p.strip_whitespace(1);
                }
                let mut value = String::new();
                let mut ignore_case = None;
                if action != Action::Exists {
                    if is_quote(p.at(p.index)) {
                        let quote = p.text[p.index];
                        let mut section_end = p.index + 1;
                        while section_end < text.len() && (text[section_end] != quote || p.is_escaped(section_end)) {
                            section_end += 1;
                        }
                        if p.at(section_end) != quote {
                            return Err("Attribute value didn't end".to_string());
                        }
                        value = s(&unescape_css(&text[p.index + 1..section_end]));
                        p.index = section_end + 1;
                    } else {
                        let value_start = p.index;
                        while p.index < text.len() && ((!is_ws(text[p.index]) && text[p.index] != 93) || p.is_escaped(p.index)) {
                            p.index += 1;
                        }
                        value = s(&unescape_css(&text[value_start..p.index]));
                    }
                    p.strip_whitespace(0);
                    let force = p.at(p.index) | 0x20;
                    if force == 115 {
                        ignore_case = Some(false);
                        p.strip_whitespace(1);
                    } else if force == 105 {
                        ignore_case = Some(true);
                        p.strip_whitespace(1);
                    }
                }
                if p.at(p.index) != 93 {
                    return Err("Attribute selector didn't terminate".to_string());
                }
                p.index += 1;
                tokens.push(Sel::Attribute { name, action, value, namespace, ignore_case });
            }
            58 => {
                if p.at(p.index + 1) == 58 {
                    p.get_name(2)?;
                    if p.at(p.index) == 40 {
                        p.read_value_with_parenthesis()?;
                    }
                    tokens.push(Sel::PseudoElement);
                    continue;
                }
                let name = lower(&s(&p.get_name(1)?));
                let mut data = Data::None;
                if p.at(p.index) == 40 {
                    if UNPACK.contains(&name.as_str()) {
                        if is_quote(p.at(p.index + 1)) {
                            return Err(format!("Pseudo-selector {name} cannot be quoted"));
                        }
                        let mut inner = Vec::new();
                        p.index = parse_selector(&mut inner, text, p.index + 1)?;
                        if p.at(p.index) != 41 {
                            return Err(format!("Missing closing parenthesis in :{name} ({})", s(text)));
                        }
                        p.index += 1;
                        data = Data::Selectors(inner);
                    } else {
                        let mut value = p.read_value_with_parenthesis()?;
                        if (name == "contains" || name == "icontains") && !value.is_empty() {
                            let quote = value[0];
                            if quote == *value.last().unwrap() && is_quote(quote) {
                                value = value[1..value.len() - 1].to_vec();
                            }
                        }
                        data = Data::Text(s(&unescape_css(&value)));
                    }
                }
                tokens.push(Sel::Pseudo { name, data });
            }
            44 => {
                finalize_subselector(subselects, &mut tokens)?;
                p.strip_whitespace(1);
            }
            _ => {
                if text[p.index..].starts_with(&u("/*")[..]) {
                    let Some(end) = text[p.index + 2..].windows(2).position(|w| w == u("*/").as_slice()).map(|at| at + p.index + 2) else {
                        return Err("Comment was not terminated".to_string());
                    };
                    p.index = end + 2;
                    if tokens.is_empty() {
                        p.strip_whitespace(0);
                    }
                    continue;
                }
                let mut namespace = None;
                let mut name;
                if first == 42 {
                    p.index += 1;
                    name = "*".to_string();
                } else if first == 124 {
                    name = String::new();
                    if p.at(p.index + 1) == 124 {
                        add_traversal(&mut tokens, Sel::ColumnCombinator)?;
                        p.strip_whitespace(2);
                        continue;
                    }
                } else if match_name(&text[p.index..]).is_some() {
                    name = s(&p.get_name(0)?);
                } else {
                    break 'main;
                }
                if p.at(p.index) == 124 && p.at(p.index + 1) != 124 {
                    namespace = Some(name);
                    if p.at(p.index + 1) == 42 {
                        name = "*".to_string();
                        p.index += 2;
                    } else {
                        name = s(&p.get_name(1)?);
                    }
                }
                tokens.push(if name == "*" { Sel::Universal { namespace } } else { Sel::Tag { name, namespace } });
            }
        }
    }
    finalize_subselector(subselects, &mut tokens)?;
    Ok(p.index)
}

/// css-what `parse`.
pub fn parse_selector_text(selector: &str) -> Res<Vec<Vec<Sel>>> {
    let text = u(selector);
    let mut subselects = Vec::new();
    let end = parse_selector(&mut subselects, &text, 0)?;
    if end < text.len() {
        return Err(format!("Unmatched selector: {}", s(&text[end..])));
    }
    Ok(subselects)
}

// ---------------------------------------------------------------------------------------------------------------
// nth-check

fn nth_parse(formula: &str) -> Res<(i64, i64)> {
    let formula = lower(crate::js_coerce::js_trim(formula));
    if formula == "even" {
        return Ok((2, 0));
    }
    if formula == "odd" {
        return Ok((2, 1));
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut idx = 0;
    let read_sign = |idx: &mut usize| -> i64 {
        if chars.get(*idx) == Some(&'-') {
            *idx += 1;
            return -1;
        }
        if chars.get(*idx) == Some(&'+') {
            *idx += 1;
        }
        1
    };
    let read_number = |idx: &mut usize| -> Option<i64> {
        let start = *idx;
        let mut value: i64 = 0;
        while *idx < chars.len() && chars[*idx].is_ascii_digit() {
            value = value.saturating_mul(10).saturating_add(chars[*idx] as i64 - 48);
            *idx += 1;
        }
        (*idx != start).then_some(value)
    };
    let skip_ws = |idx: &mut usize| {
        while *idx < chars.len() && matches!(chars[*idx], '\t' | '\n' | '\u{c}' | '\r' | ' ') {
            *idx += 1;
        }
    };
    let mut a = 0;
    let mut sign = read_sign(&mut idx);
    let mut number = read_number(&mut idx);
    if idx < chars.len() && chars[idx] == 'n' {
        idx += 1;
        a = sign * number.unwrap_or(1);
        skip_ws(&mut idx);
        if idx < chars.len() {
            sign = read_sign(&mut idx);
            skip_ws(&mut idx);
            number = read_number(&mut idx);
        } else {
            sign = 0;
            number = Some(0);
        }
    }
    match number {
        Some(number) if idx >= chars.len() => Ok((a, sign * number)),
        _ => Err(format!("n-th rule couldn't be parsed ('{formula}')")),
    }
}

enum Nth {
    True,
    False,
    Fn(Box<dyn Fn(i64) -> bool>),
}

fn nth_compile(rule: &str) -> Res<Nth> {
    let (a, b) = nth_parse(rule)?;
    let b = b - 1;
    if b < 0 && a <= 0 {
        return Ok(Nth::False);
    }
    if a == -1 {
        return Ok(Nth::Fn(Box::new(move |index| index <= b)));
    }
    if a == 0 {
        return Ok(Nth::Fn(Box::new(move |index| index == b)));
    }
    if a == 1 {
        return Ok(if b < 0 { Nth::True } else { Nth::Fn(Box::new(move |index| index >= b)) });
    }
    let abs_a = a.abs();
    let b_mod = ((b % abs_a) + abs_a) % abs_a;
    Ok(if a > 1 {
        Nth::Fn(Box::new(move |index| index >= b && index % abs_a == b_mod))
    } else {
        Nth::Fn(Box::new(move |index| index <= b && index % abs_a == b_mod))
    })
}

// ---------------------------------------------------------------------------------------------------------------
// css-select

type Test = Rc<dyn Fn(&Dom, usize) -> bool>;

#[derive(Clone)]
enum Q {
    True,
    False,
    F(Test),
    /// A compiled selector list that tests next siblings too (`:scope + a`).
    Sibling(Test),
}

impl Q {
    fn call(&self, dom: &Dom, id: usize) -> bool {
        match self {
            Q::True => true,
            Q::False => false,
            Q::F(f) | Q::Sibling(f) => f(dom, id),
        }
    }

    fn is_false(&self) -> bool {
        matches!(self, Q::False)
    }
}

fn and(next: &Q, test: impl Fn(&Dom, usize) -> bool + 'static) -> Q {
    let next = next.clone();
    Q::F(Rc::new(move |dom, id| test(dom, id) && next.call(dom, id)))
}

#[derive(Clone)]
enum Scope {
    /// The nodes the context names (`options.context`): the document at the top level, the filtered elements below.
    Nodes(Rc<Vec<usize>>),
    Placeholder(Rc<Cell<usize>>),
}

#[derive(Clone)]
struct Context {
    scope: Option<Scope>,
}

const PLACEHOLDER_NONE: usize = usize::MAX;

fn includes_scope_pseudo(token: &Sel) -> bool {
    match token {
        Sel::Pseudo { name, data } => name == "scope" || matches!(data, Data::Selectors(inner) if inner.iter().any(|tokens| tokens.iter().any(includes_scope_pseudo))),
        _ => false,
    }
}

fn quality(token: &Sel) -> i32 {
    match token {
        Sel::Universal { .. } => 50,
        Sel::Tag { .. } => 30,
        Sel::Attribute { name, action, ignore_case, .. } => {
            let base = match action {
                Action::Exists => 10,
                Action::Equals => {
                    if name == "id" {
                        9
                    } else {
                        8
                    }
                }
                Action::Not => 7,
                Action::Start | Action::End => 6,
                Action::Any => 5,
                Action::Hyphen => 4,
                Action::Element => 3,
            };
            if *ignore_case == Some(true) {
                base / 2
            } else {
                base
            }
        }
        Sel::Pseudo { name, data } => match data {
            Data::None => 3,
            _ if name == "has" || name == "contains" || name == "icontains" => 0,
            Data::Selectors(inner) => inner.iter().map(|tokens| tokens.iter().map(quality).min().unwrap_or(i32::MAX)).min().unwrap_or(0).max(0),
            Data::Text(_) => 2,
        },
        _ => -1,
    }
}

/// css-select `sortRules`: insertion sort by quality, never moving a token past a traversal.
fn sort_rules(tokens: &mut [Sel]) {
    let mut ratings: Vec<i32> = tokens.iter().map(quality).collect();
    for i in 1..tokens.len() {
        let new = ratings[i];
        if new < 0 {
            continue;
        }
        let mut j = i;
        while j > 0 && new < ratings[j - 1] {
            tokens.swap(j, j - 1);
            ratings.swap(j, j - 1);
            j -= 1;
        }
    }
}

fn absolutize(dom: &Dom, token: &mut [Vec<Sel>], context: &Option<Context>) {
    let has_context = match context {
        Some(Context { scope: Some(Scope::Placeholder(_)) }) => true,
        Some(Context { scope: Some(Scope::Nodes(nodes)) }) => nodes.iter().all(|node| dom.is_tag(*node) && dom.parent_element(*node).is_some()),
        _ => false,
    };
    for t in token.iter_mut() {
        let first_is_traversal = t.first().is_some_and(|first| first.is_sort_traversal() && !matches!(first, Sel::Descendant));
        if first_is_traversal {
        } else if has_context && !t.iter().any(includes_scope_pseudo) {
            t.insert(0, Sel::Descendant);
        } else {
            continue;
        }
        t.insert(0, Sel::Pseudo { name: "scope".to_string(), data: Data::None });
    }
}

/// css-select's options as css-select and cheerio-select pass them on.
#[derive(Clone, Default)]
struct Options {
    /// `relativeSelector === false`.
    relative_disabled: bool,
    /// `options.context`: wins over the context a caller passes.
    context: Option<Context>,
    /// `options.rootFunc`: what the leftmost rule starts from.
    root_func: Option<Q>,
}

fn compile_token(dom: &Dom, mut token: Vec<Vec<Sel>>, options: &Options, context_param: &Option<Context>) -> Res<Q> {
    let context = &options.context.clone().or_else(|| context_param.clone());
    for rules in token.iter_mut() {
        sort_rules(rules);
    }
    if !options.relative_disabled {
        absolutize(dom, &mut token, context);
    } else if token.iter().any(|t| t.first().is_some_and(Sel::is_sort_traversal)) {
        return Err("Relative selectors are not allowed when the `relativeSelector` option is disabled".to_string());
    }
    let is_array_context = context.is_some();
    let mut should_test_next_siblings = false;
    let mut result = Q::False;
    for mut rules in token {
        if rules.len() >= 2 {
            let first_is_scope = matches!(&rules[0], Sel::Pseudo { name, .. } if name == "scope");
            if first_is_scope {
                if is_array_context && matches!(rules[1], Sel::Descendant) {
                    rules[1] = Sel::FlexibleDescendant;
                } else if matches!(rules[1], Sel::Adjacent | Sel::Sibling) {
                    should_test_next_siblings = true;
                }
            }
        }
        let compiled = compile_rules(dom, &rules, options, context)?;
        result = reduce_rules(result, compiled);
    }
    if should_test_next_siblings {
        if let Q::F(f) = result {
            return Ok(Q::Sibling(f));
        }
    }
    Ok(result)
}

fn reduce_rules(a: Q, b: Q) -> Q {
    if b.is_false() || matches!(a, Q::True) {
        return a;
    }
    if a.is_false() || matches!(b, Q::True) {
        return b;
    }
    Q::F(Rc::new(move |dom, id| a.call(dom, id) || b.call(dom, id)))
}

fn compile_rules(dom: &Dom, rules: &[Sel], options: &Options, context: &Option<Context>) -> Res<Q> {
    let mut previous = options.root_func.clone().unwrap_or(Q::True);
    for rule in rules {
        if previous.is_false() {
            return Ok(Q::False);
        }
        previous = compile_general(dom, previous, rule, options, context)?;
    }
    Ok(previous)
}

fn element_parent(dom: &Dom, id: usize) -> Option<usize> {
    dom.parent_element(id)
}

fn siblings(dom: &Dom, id: usize) -> Vec<usize> {
    match dom.nodes[id].parent {
        Some(parent) => dom.nodes[parent].children.clone(),
        None => vec![id],
    }
}

fn prev_element_sibling(dom: &Dom, id: usize) -> Option<usize> {
    let list = siblings(dom, id);
    let at = list.iter().position(|sibling| *sibling == id)?;
    list[..at].iter().rev().copied().find(|sibling| dom.is_tag(*sibling))
}

fn get_next_siblings(dom: &Dom, id: usize) -> Vec<usize> {
    let list = siblings(dom, id);
    if list.len() <= 1 {
        return Vec::new();
    }
    match list.iter().position(|sibling| *sibling == id) {
        Some(at) if at + 1 < list.len() => list[at + 1..].iter().copied().filter(|sibling| dom.is_tag(*sibling)).collect(),
        _ => Vec::new(),
    }
}

fn exists_one(dom: &Dom, test: &Q, elems: &[usize]) -> bool {
    elems.iter().any(|elem| dom.is_tag(*elem) && (test.call(dom, *elem) || exists_one(dom, test, &dom.nodes[*elem].children)))
}

fn compile_general(dom: &Dom, next: Q, selector: &Sel, options: &Options, context: &Option<Context>) -> Res<Q> {
    match selector {
        Sel::PseudoElement => Err("Pseudo-elements are not supported by css-select".to_string()),
        Sel::ColumnCombinator => Err("Column combinators are not yet supported by css-select".to_string()),
        Sel::Attribute { namespace, .. } => {
            if namespace.is_some() {
                return Err("Namespaced attributes are not yet supported by css-select".to_string());
            }
            Ok(compile_attribute(next, selector))
        }
        Sel::Pseudo { name, data } => compile_pseudo(dom, next, name, data, options, context),
        Sel::Tag { name, namespace } => {
            if namespace.is_some() {
                return Err("Namespaced tag names are not yet supported by css-select".to_string());
            }
            let name = name.clone();
            Ok(Q::F(Rc::new(move |dom, id| dom.nodes[id].name == name && next.call(dom, id))))
        }
        Sel::Descendant => Ok(Q::F(Rc::new(move |dom, id| {
            let mut current = id;
            while let Some(parent) = element_parent(dom, current) {
                if next.call(dom, parent) {
                    return true;
                }
                current = parent;
            }
            false
        }))),
        Sel::FlexibleDescendant => Ok(Q::F(Rc::new(move |dom, id| {
            let mut current = id;
            loop {
                if next.call(dom, current) {
                    return true;
                }
                match element_parent(dom, current) {
                    Some(parent) => current = parent,
                    None => return false,
                }
            }
        }))),
        Sel::Parent => Ok(Q::F(Rc::new(move |dom, id| dom.nodes[id].children.iter().any(|child| dom.is_tag(*child) && next.call(dom, *child))))),
        Sel::Child => Ok(Q::F(Rc::new(move |dom, id| dom.nodes[id].parent.is_some_and(|parent| dom.is_tag(parent) && next.call(dom, parent))))),
        Sel::Sibling => Ok(Q::F(Rc::new(move |dom, id| {
            for sibling in siblings(dom, id) {
                if sibling == id {
                    break;
                }
                if dom.is_tag(sibling) && next.call(dom, sibling) {
                    return true;
                }
            }
            false
        }))),
        Sel::Adjacent => Ok(Q::F(Rc::new(move |dom, id| prev_element_sibling(dom, id).is_some_and(|previous| next.call(dom, previous))))),
        Sel::Universal { namespace } => {
            if namespace.as_deref().is_some_and(|namespace| namespace != "*") {
                return Err("Namespaced universal selectors are not yet supported by css-select".to_string());
            }
            Ok(next)
        }
    }
}

fn compile_attribute(next: Q, selector: &Sel) -> Q {
    let Sel::Attribute { name, action, value, ignore_case, .. } = selector else { return Q::False };
    let ignore = *ignore_case == Some(true);
    let value = value.clone();
    let attr_name = name.clone();
    let get = move |dom: &Dom, id: usize| dom.attrib(id, &attr_name).map(str::to_string);
    let len16 = |text: &str| text.encode_utf16().count();
    /// `text.substr(start, count)` in UTF-16 units.
    fn units_of(text: &str, from: usize, count: usize) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        let from = from.min(units.len());
        String::from_utf16_lossy(&units[from..(from + count).min(units.len())])
    }
    match action {
        Action::Equals => {
            if ignore {
                let value = lower(&value);
                and(&next, move |dom, id| get(dom, id).is_some_and(|attr| len16(&attr) == len16(&value) && lower(&attr) == value))
            } else {
                and(&next, move |dom, id| get(dom, id).as_deref() == Some(value.as_str()))
            }
        }
        Action::Hyphen => {
            let len = len16(&value);
            let value = if ignore { lower(&value) } else { value };
            and(&next, move |dom, id| {
                get(dom, id).is_some_and(|attr| {
                    let total = len16(&attr);
                    let head = units_of(&attr, 0, len);
                    let head = if ignore { lower(&head) } else { head };
                    (total == len || units_of(&attr, len, 1) == "-") && head == value
                })
            })
        }
        Action::Element => {
            if value.chars().any(is_trim_char) {
                return Q::False;
            }
            let wanted = if ignore { lower(&value) } else { value.clone() };
            let min = len16(&value);
            and(&next, move |dom, id| {
                get(dom, id).is_some_and(|attr| {
                    if len16(&attr) < min {
                        return false;
                    }
                    let haystack = if ignore { lower(&attr) } else { attr };
                    haystack.match_indices(&wanted).any(|(at, found)| {
                        let before = haystack[..at].chars().next_back().is_none_or(is_trim_char);
                        let after = haystack[at + found.len()..].chars().next().is_none_or(is_trim_char);
                        before && after
                    })
                })
            })
        }
        Action::Exists => {
            let name = name.clone();
            and(&next, move |dom, id| has_attrib(dom, id, &name))
        }
        Action::Start => {
            let len = len16(&value);
            if len == 0 {
                return Q::False;
            }
            let value = if ignore { lower(&value) } else { value };
            and(&next, move |dom, id| {
                get(dom, id).is_some_and(|attr| if ignore { len16(&attr) >= len && lower(&units_of(&attr, 0, len)) == value } else { attr.starts_with(&value) })
            })
        }
        Action::End => {
            if value.is_empty() {
                return Q::False;
            }
            let len = len16(&value);
            let value = if ignore { lower(&value) } else { value };
            and(&next, move |dom, id| {
                get(dom, id).is_some_and(|attr| if ignore { lower(&units_of(&attr, len16(&attr).saturating_sub(len), len)) == value } else { attr.ends_with(&value) })
            })
        }
        Action::Any => {
            if value.is_empty() {
                return Q::False;
            }
            let min = len16(&value);
            if ignore {
                let value = lower(&value);
                and(&next, move |dom, id| get(dom, id).is_some_and(|attr| len16(&attr) >= min && lower(&attr).contains(&value)))
            } else {
                and(&next, move |dom, id| get(dom, id).is_some_and(|attr| attr.contains(&value)))
            }
        }
        Action::Not => {
            if value.is_empty() {
                return and(&next, move |dom, id| get(dom, id).is_some_and(|attr| !attr.is_empty()));
            }
            if ignore {
                let value = lower(&value);
                and(&next, move |dom, id| get(dom, id).is_none_or(|attr| len16(&attr) != len16(&value) || lower(&attr) != value))
            } else {
                and(&next, move |dom, id| get(dom, id).as_deref() != Some(value.as_str()))
            }
        }
    }
}

fn has_attrib(dom: &Dom, id: usize, name: &str) -> bool {
    dom.nodes[id].attribs.iter().any(|(key, _)| key == name)
}

fn alias(name: &str) -> Option<&'static str> {
    Some(match name {
        "any-link" => ":is(a, area, link)[href]",
        "link" => ":any-link:not(:visited)",
        "disabled" => ":is(\n        :is(button, input, select, textarea, optgroup, option)[disabled],\n        optgroup[disabled] > option,\n        fieldset[disabled]:not(fieldset[disabled] legend:first-of-type *)\n    )",
        "enabled" => ":not(:disabled)",
        "checked" => ":is(:is(input[type=radio], input[type=checkbox])[checked], option:selected)",
        "required" => ":is(input, select, textarea)[required]",
        "optional" => ":is(input, select, textarea):not([required])",
        "selected" => "option:is([selected], select:not([multiple]):not(:has(> option[selected])) > :first-of-type)",
        "checkbox" => "[type=checkbox]",
        "file" => "[type=file]",
        "password" => "[type=password]",
        "radio" => "[type=radio]",
        "reset" => "[type=reset]",
        "image" => "[type=image]",
        "submit" => "[type=submit]",
        "parent" => ":not(:empty)",
        "header" => ":is(h1, h2, h3, h4, h5, h6)",
        "button" => ":is(button, input[type=button])",
        "input" => ":is(input, textarea, select, button)",
        "text" => "input:is(:not([type!='']), [type=text])",
        _ => return None,
    })
}

fn describe_data(selectors: &[Vec<Sel>]) -> String {
    selectors.iter().map(|tokens| tokens.iter().map(|_| "[object Object]").collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join(",")
}

fn compile_pseudo(dom: &Dom, next: Q, name: &str, data: &Data, options: &Options, context: &Option<Context>) -> Res<Q> {
    let plain = &Options::default();
    if let Data::Selectors(selectors) = data {
        return match name {
            "is" | "matches" | "where" => is_subselect(dom, next, selectors, plain, context),
            "not" => {
                let func = compile_token(dom, selectors.clone(), plain, context)?;
                Ok(match func {
                    Q::False => next,
                    Q::True => Q::False,
                    func => Q::F(Rc::new(move |dom, id| !func.call(dom, id) && next.call(dom, id))),
                })
            }
            "has" => compile_has(dom, next, selectors),
            _ => Err(format!("Unknown pseudo-class :{name}({})", describe_data(selectors))),
        };
    }
    if let Some(text) = alias(name) {
        if !matches!(data, Data::None) {
            return Err(format!("Pseudo {name} doesn't have any arguments"));
        }
        let parsed = parse_selector_text(text)?;
        return is_subselect(dom, next, &parsed, plain, context);
    }
    let _ = options;
    match name {
        "contains" | "icontains" => {
            let Data::Text(text) = data else {
                // css-select reads `text.includes` of null.
                return Err("Cannot read properties of null (reading 'includes')".to_string());
            };
            if name == "contains" {
                let text = text.clone();
                Ok(and(&next, move |dom, id| dom.get_text(id).contains(&text)))
            } else {
                let text = lower(text);
                Ok(and(&next, move |dom, id| lower(&dom.get_text(id)).contains(&text)))
            }
        }
        "nth-child" | "nth-last-child" | "nth-of-type" | "nth-last-of-type" => {
            let Data::Text(rule) = data else { return Err("Cannot read properties of null (reading 'trim')".to_string()) };
            let func = match nth_compile(rule)? {
                Nth::False => return Ok(Q::False),
                Nth::True => return Ok(Q::F(Rc::new(move |dom, id| dom.nodes[id].parent.is_some_and(|parent| dom.is_tag(parent)) && next.call(dom, id)))),
                Nth::Fn(func) => func,
            };
            let name = name.to_string();
            Ok(Q::F(Rc::new(move |dom, id| {
                let list = siblings(dom, id);
                let same_type = name.ends_with("of-type");
                let mut position = 0i64;
                let iter: Box<dyn Iterator<Item = &usize>> = if name.contains("last") { Box::new(list.iter().rev()) } else { Box::new(list.iter()) };
                for sibling in iter {
                    if *sibling == id {
                        break;
                    }
                    if dom.is_tag(*sibling) && (!same_type || dom.nodes[*sibling].name == dom.nodes[id].name) {
                        position += 1;
                    }
                }
                func(position) && next.call(dom, id)
            })))
        }
        "root" => Ok(Q::F(Rc::new(move |dom, id| dom.nodes[id].parent.is_none_or(|parent| !dom.is_tag(parent)) && next.call(dom, id)))),
        "scope" => Ok(match context.as_ref().and_then(|context| context.scope.clone()) {
            None => Q::F(Rc::new(move |dom, id| dom.nodes[id].parent.is_none_or(|parent| !dom.is_tag(parent)) && next.call(dom, id))),
            Some(Scope::Nodes(nodes)) if nodes.is_empty() => Q::F(Rc::new(move |dom, id| dom.nodes[id].parent.is_none_or(|parent| !dom.is_tag(parent)) && next.call(dom, id))),
            Some(Scope::Nodes(nodes)) => Q::F(Rc::new(move |dom, id| nodes.contains(&id) && next.call(dom, id))),
            Some(Scope::Placeholder(cell)) => Q::F(Rc::new(move |dom, id| cell.get() == id && next.call(dom, id))),
        }),
        "hover" | "visited" | "active" => Ok(Q::False),
        "empty" | "first-child" | "last-child" | "first-of-type" | "last-of-type" | "only-of-type" | "only-child" => {
            if !matches!(data, Data::None) {
                return Err(format!("Pseudo-class :{name} doesn't have any arguments"));
            }
            let name = name.to_string();
            Ok(Q::F(Rc::new(move |dom, id| structural(dom, id, &name) && next.call(dom, id))))
        }
        _ => Err(format!("Unknown pseudo-class :{name}")),
    }
}

fn structural(dom: &Dom, id: usize, name: &str) -> bool {
    let list = siblings(dom, id);
    let same = |sibling: usize| dom.is_tag(sibling) && dom.nodes[sibling].name == dom.nodes[id].name;
    match name {
        "empty" => !dom.nodes[id].children.iter().any(|child| dom.is_tag(*child) || !dom.get_text(*child).is_empty()),
        "first-child" => prev_element_sibling(dom, id).is_none(),
        "last-child" => {
            for sibling in list.iter().rev() {
                if *sibling == id {
                    return true;
                }
                if dom.is_tag(*sibling) {
                    break;
                }
            }
            false
        }
        "first-of-type" => {
            for sibling in &list {
                if *sibling == id {
                    return true;
                }
                if same(*sibling) {
                    break;
                }
            }
            false
        }
        "last-of-type" => {
            for sibling in list.iter().rev() {
                if *sibling == id {
                    return true;
                }
                if same(*sibling) {
                    break;
                }
            }
            false
        }
        "only-of-type" => list.iter().all(|sibling| *sibling == id || !same(*sibling)),
        _ => list.iter().all(|sibling| *sibling == id || !dom.is_tag(*sibling)),
    }
}

fn is_subselect(dom: &Dom, next: Q, selectors: &[Vec<Sel>], options: &Options, context: &Option<Context>) -> Res<Q> {
    let func = compile_token(dom, selectors.to_vec(), options, context)?;
    Ok(match func {
        Q::True => next,
        Q::False => Q::False,
        func => Q::F(Rc::new(move |dom, id| func.call(dom, id) && next.call(dom, id))),
    })
}

fn compile_has(dom: &Dom, next: Q, subselect: &[Vec<Sel>]) -> Res<Q> {
    let has_traversal = subselect.iter().any(|tokens| tokens.iter().any(Sel::is_sort_traversal));
    let cell = Rc::new(Cell::new(PLACEHOLDER_NONE));
    let context = has_traversal.then(|| Context { scope: Some(Scope::Placeholder(cell.clone())) });
    let compiled = compile_token(dom, subselect.to_vec(), &Options::default(), &context)?;
    if compiled.is_false() {
        return Ok(Q::False);
    }
    let sibling_test = matches!(compiled, Q::Sibling(_));
    let has_element = compiled.clone();
    if context.is_some() && !matches!(compiled, Q::True) {
        return Ok(Q::F(Rc::new(move |dom, id| {
            if !next.call(dom, id) {
                return false;
            }
            cell.set(id);
            let mut candidates = dom.nodes[id].children.clone();
            if sibling_test {
                candidates.extend(get_next_siblings(dom, id));
            }
            exists_one(dom, &has_element, &candidates)
        })));
    }
    Ok(Q::F(Rc::new(move |dom, id| next.call(dom, id) && exists_one(dom, &has_element, &dom.nodes[id].children))))
}

// ---------------------------------------------------------------------------------------------------------------
// cheerio-select: the positional pseudos and how a selector is split around them

fn is_filter_token(token: &Sel) -> bool {
    match token {
        Sel::Pseudo { name, data } => {
            matches!(name.as_str(), "first" | "last" | "eq" | "gt" | "nth" | "lt" | "even" | "odd")
                || (name == "not" && matches!(data, Data::Selectors(inner) if inner.iter().any(|selector| selector.iter().any(is_filter_token))))
        }
        _ => false,
    }
}

/// `groupSelectors`: `(plain, filtered)`.
fn group_selectors(selectors: Vec<Vec<Sel>>) -> (Vec<Vec<Sel>>, Vec<Vec<Sel>>) {
    selectors.into_iter().partition(|selector| !selector.iter().any(is_filter_token))
}

/// What cheerio-select passes as `root`: a list of nodes or one node.
enum Root {
    Node(usize),
    List(Vec<usize>),
}

impl Root {
    fn as_context(&self) -> Option<Context> {
        let nodes = match self {
            Root::Node(node) => vec![*node],
            Root::List(list) => list.clone(),
        };
        Some(Context { scope: Some(Scope::Nodes(Rc::new(nodes))) })
    }
}

/// domutils `removeSubsets`: duplicates and descendants of other listed nodes go.
fn remove_subsets(dom: &Dom, nodes: &mut Vec<usize>) {
    let mut idx = nodes.len();
    while idx > 0 {
        idx -= 1;
        let node = nodes[idx];
        if idx > 0 && nodes[..idx].contains(&node) {
            nodes.remove(idx);
            continue;
        }
        let mut ancestor = dom.nodes[node].parent;
        while let Some(current) = ancestor {
            if nodes.contains(&current) {
                nodes.remove(idx);
                break;
            }
            ancestor = dom.nodes[current].parent;
        }
    }
}

/// css-select `prepareContext`.
fn prepare_context(dom: &Dom, root: &Root, test_next_siblings: bool) -> Vec<usize> {
    let mut elems = match root {
        Root::List(list) => list.clone(),
        Root::Node(node) if test_next_siblings => vec![*node],
        Root::Node(node) => return dom.nodes[*node].children.clone(),
    };
    if test_next_siblings {
        for i in 0..elems.len() {
            let next = get_next_siblings(dom, elems[i]);
            elems.extend(next);
        }
    }
    remove_subsets(dom, &mut elems);
    elems
}

/// domutils `find(test, elems, true, limit)` with `isTag(node) && query(node)`.
fn find_in(dom: &Dom, query: &Q, nodes: &[usize], limit: &mut f64, found: &mut Vec<usize>) -> bool {
    for node in nodes {
        if dom.is_tag(*node) && query.call(dom, *node) {
            found.push(*node);
            *limit -= 1.0;
            if *limit <= 0.0 {
                return true;
            }
        }
        if !dom.nodes[*node].children.is_empty() && find_in(dom, query, &dom.nodes[*node].children, limit, found) {
            return true;
        }
    }
    false
}

fn find_elements(dom: &Dom, root: &Root, selector: Vec<Vec<Sel>>, options: &Options, limit: f64) -> Res<Vec<usize>> {
    let query = compile_token(dom, selector, options, &root.as_context())?;
    let elems = prepare_context(dom, root, matches!(query, Q::Sibling(_)));
    let mut found = Vec::new();
    let mut remaining = limit;
    find_in(dom, &query, &elems, &mut remaining, &mut found);
    Ok(found)
}

fn filter_elements(dom: &Dom, elements: &[usize], selector: Vec<Vec<Sel>>, options: &Options) -> Res<Vec<usize>> {
    let els: Vec<usize> = elements.iter().copied().filter(|node| dom.is_tag(*node)).collect();
    if els.is_empty() {
        return Ok(els);
    }
    let query = compile_token(dom, selector, options, &None)?;
    if matches!(query, Q::True) {
        return Ok(els);
    }
    Ok(els.into_iter().filter(|node| query.call(dom, *node)).collect())
}

fn parse_int_data(data: &Data) -> f64 {
    match data {
        Data::Text(text) => crate::js_coerce::parse_int10(text),
        _ => f64::NAN,
    }
}

fn get_limit(name: &str, data: &Data, part_limit: f64) -> f64 {
    let num = parse_int_data(data);
    match name {
        "first" => 1.0,
        "nth" | "eq" => {
            if num.is_finite() {
                if num >= 0.0 {
                    num + 1.0
                } else {
                    f64::INFINITY
                }
            } else {
                0.0
            }
        }
        "lt" => {
            if num.is_finite() {
                if num >= 0.0 {
                    num.min(part_limit)
                } else {
                    f64::INFINITY
                }
            } else {
                0.0
            }
        }
        "gt" => {
            if num.is_finite() {
                f64::INFINITY
            } else {
                0.0
            }
        }
        "odd" => 2.0 * part_limit,
        "even" => 2.0 * part_limit - 1.0,
        _ => f64::INFINITY,
    }
}

fn filter_by_position(dom: &Dom, name: &str, elems: Vec<usize>, data: &Data, options: &Options) -> Res<Vec<usize>> {
    let num = parse_int_data(data);
    let len = elems.len() as f64;
    Ok(match name {
        "first" | "lt" => elems,
        "last" => elems.last().map_or_else(Vec::new, |last| vec![*last]),
        "nth" | "eq" => {
            if num.is_finite() && num.abs() < len {
                let at = if num < 0.0 { len + num } else { num } as usize;
                vec![elems[at]]
            } else {
                Vec::new()
            }
        }
        "gt" => {
            if num.is_finite() {
                let start = num + 1.0;
                let start = if start < 0.0 { (len + start).max(0.0) } else { start.min(len) } as usize;
                elems[start..].to_vec()
            } else {
                Vec::new()
            }
        }
        "even" => elems.iter().enumerate().filter(|(index, _)| index % 2 == 0).map(|(_, node)| *node).collect(),
        "odd" => elems.iter().enumerate().filter(|(index, _)| index % 2 == 1).map(|(_, node)| *node).collect(),
        "not" => {
            let Data::Selectors(inner) = data else { return Ok(elems) };
            let filtered = filter_parsed(dom, inner.clone(), &elems, options)?;
            elems.into_iter().filter(|node| !filtered.contains(node)).collect()
        }
        _ => elems,
    })
}

/// `filterParsed`.
fn filter_parsed(dom: &Dom, selector: Vec<Vec<Sel>>, elements: &[usize], options: &Options) -> Res<Vec<usize>> {
    if elements.is_empty() {
        return Ok(Vec::new());
    }
    let (plain, filtered_selectors) = group_selectors(selector);
    let mut found: Option<Vec<usize>> = None;
    if !plain.is_empty() {
        let filtered = filter_elements(dom, elements, plain, options)?;
        if filtered_selectors.is_empty() {
            return Ok(filtered);
        }
        if !filtered.is_empty() {
            found = Some(filtered);
        }
    }
    let count = filtered_selectors.len();
    for (i, filtered_selector) in filtered_selectors.into_iter().enumerate() {
        if found.as_ref().is_some_and(|found| unique_len(found) == elements.len()) {
            break;
        }
        let missing = match &found {
            Some(found) => elements.iter().filter(|node| dom.is_tag(**node) && !found.contains(node)).count(),
            None => elements.len(),
        };
        if missing == 0 {
            break;
        }
        let filtered = filter_by_selector(dom, filtered_selector, elements, options)?;
        if !filtered.is_empty() {
            match &mut found {
                None => {
                    if i == count - 1 {
                        return Ok(filtered);
                    }
                    found = Some(filtered);
                }
                Some(found) => found.extend(filtered),
            }
        }
    }
    Ok(match found {
        Some(found) => {
            if unique_len(&found) == elements.len() {
                elements.to_vec()
            } else {
                elements.iter().copied().filter(|node| found.contains(node)).collect()
            }
        }
        None => Vec::new(),
    })
}

fn unique_len(nodes: &[usize]) -> usize {
    let mut seen: Vec<usize> = nodes.to_vec();
    seen.sort_unstable();
    seen.dedup();
    seen.len()
}

fn filter_by_selector(dom: &Dom, mut selector: Vec<Sel>, elements: &[usize], options: &Options) -> Res<Vec<usize>> {
    if selector.iter().any(Sel::is_traversal) {
        let mut opts = options.clone();
        opts.context = Some(Context { scope: Some(Scope::Nodes(Rc::new(elements.to_vec()))) });
        opts.relative_disabled = true;
        selector.push(Sel::Pseudo { name: "scope".to_string(), data: Data::None });
        return find_filter_elements(dom, &Root::Node(dom.document()), selector, &opts, true, elements.len() as f64);
    }
    find_filter_elements(dom, &Root::List(elements.to_vec()), selector, options, false, elements.len() as f64)
}

fn find_filter_elements(dom: &Dom, root: &Root, selector: Vec<Sel>, options: &Options, query_for_selector: bool, total_limit: f64) -> Res<Vec<usize>> {
    let filter_index = selector.iter().position(is_filter_token).unwrap_or(0);
    let sub: Vec<Sel> = selector[..filter_index].to_vec();
    let Sel::Pseudo { name: filter_name, data: filter_data } = selector[filter_index].clone() else { return Ok(Vec::new()) };
    let part_limit = if selector.len() - 1 == filter_index { total_limit } else { f64::INFINITY };
    let limit = get_limit(&filter_name, &filter_data, part_limit);
    if limit == 0.0 {
        return Ok(Vec::new());
    }
    let elems_no_limit: Vec<usize> = if sub.is_empty() {
        match root {
            Root::Node(node) => dom.nodes[*node].children.iter().copied().filter(|child| dom.is_tag(*child)).collect(),
            Root::List(list) => list.iter().copied().filter(|node| dom.is_tag(*node)).collect(),
        }
    } else if query_for_selector || sub.iter().any(Sel::is_traversal) {
        find_elements(dom, root, vec![sub], options, limit)?
    } else {
        let list = match root {
            Root::List(list) => list.clone(),
            Root::Node(node) => vec![*node],
        };
        filter_elements(dom, &list, vec![sub], options)?
    };
    let keep = if limit.is_infinite() { elems_no_limit.len() } else { (limit as usize).min(elems_no_limit.len()) };
    let elems = elems_no_limit[..keep].to_vec();
    let mut result = filter_by_position(dom, &filter_name, elems, &filter_data, options)?;
    if result.is_empty() || selector.len() == filter_index + 1 {
        return Ok(result);
    }
    let mut remaining: Vec<Sel> = selector[filter_index + 1..].to_vec();
    let remaining_has_traversal = remaining.iter().any(Sel::is_traversal);
    let mut options = options.clone();
    if remaining_has_traversal {
        if remaining[0].is_traversal() {
            if matches!(remaining[0], Sel::Sibling | Sel::Adjacent) {
                result = prepare_context(dom, &Root::List(result), true);
            }
            remaining.insert(0, Sel::Universal { namespace: None });
        }
        options.relative_disabled = true;
        let allowed = Rc::new(result.clone());
        options.root_func = Some(Q::F(Rc::new(move |_, id| allowed.contains(&id))));
    } else if options.root_func.as_ref().is_some_and(|root_func| !matches!(root_func, Q::True)) {
        options.root_func = Some(Q::True);
    }
    if remaining.iter().any(is_filter_token) {
        find_filter_elements(dom, &Root::List(result), remaining, &options, false, total_limit)
    } else if remaining_has_traversal {
        find_elements(dom, &Root::List(result), vec![remaining], &options, total_limit)
    } else {
        filter_elements(dom, &result, vec![remaining], &options)
    }
}

/// `reContextSelector`: `^\s*(?:[+~]|:scope\b)`.
fn is_context_selector(selector: &str) -> bool {
    let rest = selector.trim_start_matches(is_trim_char);
    rest.starts_with(['+', '~'])
        || rest.strip_prefix(":scope").is_some_and(|after| !after.chars().next().is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_'))
}

/// `$(selector)` on the document (cheerio's `find` on the root with cheerio-select): the matching elements in document order.
pub fn select(dom: &Dom, selector: &str) -> Res<Vec<usize>> {
    let parsed = parse_selector_text(selector)?;
    let (plain, filtered) = group_selectors(parsed);
    let root = Root::List(if is_context_selector(selector) { vec![dom.document()] } else { dom.nodes[dom.document()].children.clone() });
    let options = Options { relative_disabled: false, context: Some(Context { scope: Some(Scope::Nodes(Rc::new(vec![dom.document()]))) }), root_func: None };
    let mut results: Vec<Vec<usize>> = Vec::new();
    for selector in filtered {
        results.push(find_filter_elements(dom, &root, selector, &options, true, f64::INFINITY)?);
    }
    if !plain.is_empty() {
        results.push(find_elements(dom, &root, plain, &options, f64::INFINITY)?);
    }
    Ok(match results.len() {
        0 => Vec::new(),
        1 => results.pop().unwrap(),
        _ => {
            let mut all: Vec<usize> = results.into_iter().flatten().collect();
            // domutils `uniqueSort`: document order; node ids follow the order of the source.
            all.sort_unstable();
            all.dedup();
            all
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nodes::xmldom::parse_document;

    fn count(xml: &str, selector: &str) -> Result<usize, String> {
        let dom = parse_document(&xml.encode_utf16().collect::<Vec<_>>());
        select(&dom, selector).map(|found| found.len())
    }

    #[test]
    fn the_selectors_of_the_fixture() {
        let doc = r#"<ui id="root"><panel id="main" class="big wide"><button class="ok"/><button class="cancel" disabled="true"/><label>Hi &amp; bye</label></panel><panel id="side"><button class="ok extra"/></panel></ui>"#;
        assert_eq!(count(doc, "button"), Ok(3));
        assert_eq!(count(doc, "button:not(.ok)"), Ok(1));
        assert_eq!(count(doc, "panel:has(.extra)"), Ok(1));
        assert_eq!(count(doc, ".cancel + label"), Ok(1));
        assert_eq!(count(doc, ":root"), Ok(1));
        assert_eq!(count(doc, "label:contains(\"bye\")"), Ok(1));
        assert!(count(doc, "button[").is_err());
    }
}
