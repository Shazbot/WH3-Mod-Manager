//! `parseJsonWithoutDuplicateKeys` (`src/nativePatches/json.ts`): a strict JSON parser that rejects duplicate object keys,
//! with its error texts (character positions in UTF-16 code units). Objects come out in JavaScript property order
//! (array-index keys first, ascending).
use whmm_core::json::{Json, JsonObject};

struct Parser<'a> {
    source: &'a [u16],
    index: usize,
}

type Res<T> = Result<T, String>;

fn is_index_key(key: &str) -> Option<u32> {
    if key.is_empty() || (key.len() > 1 && key.starts_with('0')) || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    key.parse::<u32>().ok().filter(|value| *value != u32::MAX)
}

/// Properties in the order JavaScript enumerates them.
pub fn js_property_order(entries: Vec<(String, Json)>) -> JsonObject {
    let (mut numeric, rest): (Vec<_>, Vec<_>) = entries.into_iter().partition(|(key, _)| is_index_key(key).is_some());
    numeric.sort_by_key(|(key, _)| is_index_key(key));
    let mut object = JsonObject::new();
    for (key, value) in numeric.into_iter().chain(rest) {
        object.insert(key, value);
    }
    object
}

impl Parser<'_> {
    fn fail<T>(&self, message: &str) -> Res<T> {
        Err(format!("Invalid JSON at character {}: {message}", self.index))
    }

    fn at(&self, index: usize) -> Option<u16> {
        self.source.get(index).copied()
    }

    fn whitespace(&mut self) {
        while matches!(self.at(self.index), Some(0x09 | 0x0a | 0x0d | 0x20)) {
            self.index += 1;
        }
    }

    fn string(&mut self) -> Res<String> {
        if self.at(self.index) != Some(u16::from(b'"')) {
            return self.fail("expected a string");
        }
        let start = self.index;
        self.index += 1;
        while self.index < self.source.len() {
            let unit = self.source[self.index];
            self.index += 1;
            if unit == u16::from(b'"') {
                return match decode_string(&self.source[start..self.index]) {
                    Some(text) => Ok(text),
                    None => self.fail("invalid string escape"),
                };
            }
            if unit == u16::from(b'\\') {
                if self.index >= self.source.len() {
                    return self.fail("unterminated escape");
                }
                self.index += 1;
            } else if unit < 0x20 {
                return self.fail("unescaped control character in string");
            }
        }
        self.fail("unterminated string")
    }

    fn value(&mut self, depth: usize) -> Res<Json> {
        if depth > 64 {
            return self.fail("maximum nesting depth exceeded");
        }
        self.whitespace();
        match self.at(self.index) {
            Some(unit) if unit == u16::from(b'"') => return self.string().map(Json::Str),
            Some(unit) if unit == u16::from(b'{') => {
                self.index += 1;
                self.whitespace();
                let mut entries: Vec<(String, Json)> = Vec::new();
                if self.at(self.index) == Some(u16::from(b'}')) {
                    self.index += 1;
                    return Ok(Json::Obj(JsonObject::new()));
                }
                loop {
                    self.whitespace();
                    let key = self.string()?;
                    if entries.iter().any(|(existing, _)| *existing == key) {
                        return self.fail(&format!("duplicate object key {}", Json::Str(key).to_json_string()));
                    }
                    self.whitespace();
                    let colon = self.at(self.index);
                    self.index += 1;
                    if colon != Some(u16::from(b':')) {
                        return self.fail("expected ':' after object key");
                    }
                    let value = self.value(depth + 1)?;
                    entries.push((key, value));
                    self.whitespace();
                    let delimiter = self.at(self.index);
                    self.index += 1;
                    if delimiter == Some(u16::from(b'}')) {
                        return Ok(Json::Obj(js_property_order(entries)));
                    }
                    if delimiter != Some(u16::from(b',')) {
                        return self.fail("expected ',' or '}' in object");
                    }
                }
            }
            Some(unit) if unit == u16::from(b'[') => {
                self.index += 1;
                self.whitespace();
                let mut items = Vec::new();
                if self.at(self.index) == Some(u16::from(b']')) {
                    self.index += 1;
                    return Ok(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.whitespace();
                    let delimiter = self.at(self.index);
                    self.index += 1;
                    if delimiter == Some(u16::from(b']')) {
                        return Ok(Json::Arr(items));
                    }
                    if delimiter != Some(u16::from(b',')) {
                        return self.fail("expected ',' or ']' in array");
                    }
                }
            }
            _ => {}
        }
        for (literal, value) in [("true", Json::Bool(true)), ("false", Json::Bool(false)), ("null", Json::Null)] {
            let units: Vec<u16> = literal.encode_utf16().collect();
            if self.source[self.index.min(self.source.len())..].starts_with(&units) {
                self.index += units.len();
                return Ok(value);
            }
        }
        let rest = &self.source[self.index.min(self.source.len())..];
        let length = number_length(rest);
        if length > 0 {
            let text = String::from_utf16_lossy(&rest[..length]);
            self.index += length;
            let parsed: f64 = text.parse().unwrap_or(f64::NAN);
            if !parsed.is_finite() {
                return self.fail("number is not finite");
            }
            return Ok(Json::Num(parsed));
        }
        self.fail("expected a JSON value")
    }
}

/// The length of `^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?` at the start of `rest`.
fn number_length(rest: &[u16]) -> usize {
    let digit = |index: usize| rest.get(index).is_some_and(|unit| (u16::from(b'0')..=u16::from(b'9')).contains(unit));
    let mut at = 0;
    if rest.first() == Some(&u16::from(b'-')) {
        at += 1;
    }
    if !digit(at) {
        return 0;
    }
    if rest[at] == u16::from(b'0') {
        at += 1;
    } else {
        while digit(at) {
            at += 1;
        }
    }
    if rest.get(at) == Some(&u16::from(b'.')) && digit(at + 1) {
        at += 1;
        while digit(at) {
            at += 1;
        }
    }
    if matches!(rest.get(at), Some(unit) if *unit == u16::from(b'e') || *unit == u16::from(b'E')) {
        let mut exponent = at + 1;
        if matches!(rest.get(exponent), Some(unit) if *unit == u16::from(b'+') || *unit == u16::from(b'-')) {
            exponent += 1;
        }
        if digit(exponent) {
            while digit(exponent) {
                exponent += 1;
            }
            at = exponent;
        }
    }
    at
}

/// `JSON.parse` of a quoted string literal: `None` for an invalid escape.
fn decode_string(literal: &[u16]) -> Option<String> {
    let inner = &literal[1..literal.len() - 1];
    let mut units: Vec<u16> = Vec::with_capacity(inner.len());
    let mut index = 0;
    while index < inner.len() {
        let unit = inner[index];
        index += 1;
        if unit != u16::from(b'\\') {
            units.push(unit);
            continue;
        }
        let escape = *inner.get(index)?;
        index += 1;
        match u8::try_from(escape).ok()? {
            b'"' => units.push(0x22),
            b'\\' => units.push(0x5c),
            b'/' => units.push(0x2f),
            b'b' => units.push(0x08),
            b'f' => units.push(0x0c),
            b'n' => units.push(0x0a),
            b'r' => units.push(0x0d),
            b't' => units.push(0x09),
            b'u' => {
                let hex = inner.get(index..index + 4)?;
                let text = String::from_utf16(hex).ok()?;
                if !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    return None;
                }
                units.push(u16::from_str_radix(&text, 16).ok()?);
                index += 4;
            }
            _ => return None,
        }
    }
    Some(String::from_utf16_lossy(&units))
}

pub fn parse_json_without_duplicate_keys(source: &str) -> Res<Json> {
    let units: Vec<u16> = source.encode_utf16().collect();
    let mut parser = Parser { source: &units, index: 0 };
    let value = parser.value(0)?;
    parser.whitespace();
    if parser.index != units.len() {
        return parser.fail("unexpected trailing input");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_like_the_typescript_parser_and_names_its_failures() {
        let value = parse_json_without_duplicate_keys(r#" {"b":1,"2":[true,null,-0.5e1],"1":"xA\n","a":{}} "#).unwrap();
        assert_eq!(value.to_json_string(), r#"{"1":"xA\n","2":[true,null,-5],"b":1,"a":{}}"#);
        let error = |text: &str| parse_json_without_duplicate_keys(text).unwrap_err();
        assert_eq!(error(r#"{"a":1,"a":2}"#), r#"Invalid JSON at character 10: duplicate object key "a""#);
        assert_eq!(error("[1,]"), "Invalid JSON at character 3: expected a JSON value");
        assert_eq!(error("{} x"), "Invalid JSON at character 3: unexpected trailing input");
        assert_eq!(error(r#"{"a" 1}"#), "Invalid JSON at character 6: expected ':' after object key");
        assert_eq!(error("\"abc"), "Invalid JSON at character 4: unterminated string");
        assert_eq!(error(r#""\x""#), "Invalid JSON at character 4: invalid string escape");
        assert_eq!(error("1e999"), "Invalid JSON at character 5: number is not finite");
        assert_eq!(error("[1 2]"), "Invalid JSON at character 4: expected ',' or ']' in array");
        assert_eq!(error(&format!("{}1{}", "[".repeat(66), "]".repeat(66))), "Invalid JSON at character 65: maximum nesting depth exceeded");
    }
}
