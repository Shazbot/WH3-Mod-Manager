//! Steam discovery file parsing. The TypeScript layer still chooses among paths;
//! this module owns the VDF/ACF text reads and their value semantics.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Object(Vec<(String, Value)>),
    String(String),
    Number(f64),
    Bool(bool),
    Null,
    Undefined,
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }
}

fn parse_js_number(raw: &str) -> Option<f64> {
    let raw = trim_ecma_whitespace(raw);
    if raw.is_empty() {
        return Some(0.0);
    }
    match raw {
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        "NaN" | "+NaN" | "-NaN" | "Inf" | "+Inf" | "-Inf" => return None,
        _ => {}
    }
    let unsigned = raw
        .strip_prefix('+')
        .or_else(|| raw.strip_prefix('-'))
        .unwrap_or(raw);
    if unsigned.len() != raw.len()
        && (unsigned.starts_with("0x")
            || unsigned.starts_with("0X")
            || unsigned.starts_with("0b")
            || unsigned.starts_with("0B")
            || unsigned.starts_with("0o")
            || unsigned.starts_with("0O"))
    {
        return None;
    }
    if let Some(hex) = raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16)
            .ok()
            .map(|number| number as f64);
    }
    if let Some(binary) = raw.strip_prefix("0b").or_else(|| raw.strip_prefix("0B")) {
        return u64::from_str_radix(binary, 2)
            .ok()
            .map(|number| number as f64);
    }
    if let Some(octal) = raw.strip_prefix("0o").or_else(|| raw.strip_prefix("0O")) {
        return u64::from_str_radix(octal, 8)
            .ok()
            .map(|number| number as f64);
    }
    if !raw.chars().all(|character| {
        character.is_ascii_digit() || matches!(character, '.' | '+' | '-' | 'e' | 'E')
    }) {
        return None;
    }
    raw.parse::<f64>().ok().filter(|number| !number.is_nan())
}

fn parse_value(raw: &str) -> Value {
    if !raw.is_empty() {
        if let Some(number) = parse_js_number(raw) {
            return Value::Number(number);
        }
    }
    if !raw.is_empty() {
        if raw == "true" {
            return Value::Bool(true);
        }
        if raw == "false" {
            return Value::Bool(false);
        }
        if raw == "null" {
            return Value::Null;
        }
        if raw == "undefined" {
            return Value::Undefined;
        }
    }
    Value::String(raw.to_owned())
}

fn quoted_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i] == b'"' {
            return Some(i);
        } else {
            i += 1;
        }
    }
    None
}

fn token_key(line: &str) -> Option<(String, usize)> {
    let bytes = line.as_bytes();
    if bytes.first() == Some(&b'"') {
        let end = quoted_end(line, 0)?;
        if end == 1 {
            return None;
        }
        return Some((line[1..end].to_owned(), end + 1));
    }
    let end = bytes
        .iter()
        .position(|byte| {
            !byte.is_ascii_lowercase() && !byte.is_ascii_digit() && *byte != b'-' && *byte != b'_'
        })
        .unwrap_or(bytes.len());
    (end > 0).then(|| (line[..end].to_owned(), end))
}

fn parse_line_value(line: &str, value_start: usize) -> Option<(Value, bool)> {
    let rest = &line[value_start..];
    let rest = rest.trim_start_matches([' ', '\t']);
    if rest.is_empty() {
        return None;
    }
    if rest.starts_with('"') {
        if let Some(end) = quoted_end(rest, 0) {
            return Some((parse_value(&rest[1..end]), false));
        }
        return Some((Value::String(rest[1..].to_owned()), true));
    }
    let end = rest
        .bytes()
        .position(|byte| {
            !byte.is_ascii_lowercase() && !byte.is_ascii_digit() && byte != b'-' && byte != b'_'
        })
        .unwrap_or(rest.len());
    (end > 0).then(|| (parse_value(&rest[..end]), false))
}

#[derive(Default)]
struct Frame {
    entries: Vec<(String, Value)>,
    pending_key: Option<String>,
}

fn trim_ecma_whitespace(text: &str) -> &str {
    text.trim_matches(|c: char| {
        let mut units = [0; 2];
        let encoded = c.encode_utf16(&mut units);
        encoded.len() == 1 && crate::js::is_js_whitespace(encoded[0])
    })
}

fn parse_vdf(contents: &str) -> Result<Value, String> {
    let mut stack: Vec<Frame> = vec![Frame::default()];
    let mut expect_brace = false;
    let mut in_comment = false;
    let lines: Vec<&str> = contents.split('\n').collect();
    let mut index = 0;

    while index < lines.len() {
        let mut line = trim_ecma_whitespace(lines[index]).to_owned();
        if line.starts_with("/*") && line.ends_with("*/") {
            index += 1;
            continue;
        }
        if line.starts_with("/*") {
            in_comment = true;
            index += 1;
            continue;
        }
        if line.ends_with("*/") {
            in_comment = false;
            index += 1;
            continue;
        }
        if in_comment || line.is_empty() || line.starts_with('/') {
            index += 1;
            continue;
        }
        if line.starts_with('{') {
            expect_brace = false;
            if stack.is_empty() {
                return Err(format!("VDF | Parse: Invalid syntax on line {}", index + 1));
            }
            index += 1;
            continue;
        }
        if expect_brace {
            return Err(format!("VDF | Parse: Invalid syntax on line {}", index + 1));
        }
        if line.starts_with('}') {
            if let Some(frame) = stack.pop() {
                if let (Some(parent), Some(key)) = (stack.last_mut(), frame.pending_key) {
                    parent.entries_set(key, Value::Object(frame.entries));
                }
            }
            index += 1;
            continue;
        }

        let Some((key, key_end)) = token_key(&line) else {
            return Err(format!("VDF | Parse: Invalid syntax on line {}", index + 1));
        };
        let mut parsed = parse_line_value(&line, key_end);
        while matches!(parsed, Some((_, true))) {
            index += 1;
            if index >= lines.len() {
                return Err("VDF | Parse: Unterminated quoted value".to_owned());
            }
            line.push('\n');
            line.push_str(lines[index]);
            parsed = parse_line_value(&line, key_end);
        }
        if let Some((value, _)) = parsed {
            stack
                .last_mut()
                .ok_or_else(|| format!("VDF | Parse: Invalid syntax on line {}", index + 1))?
                .entries_set(key, value);
        } else {
            let parent = stack
                .last_mut()
                .ok_or_else(|| format!("VDF | Parse: Invalid syntax on line {}", index + 1))?;
            let child_entries = match parent.entries_get(&key) {
                None | Some(Value::Undefined) => {
                    parent.entries_set(key.clone(), Value::Undefined);
                    Vec::new()
                }
                Some(Value::Object(entries)) => entries.clone(),
                Some(_) => {
                    return Err(format!("VDF | Parse: Invalid syntax on line {}", index + 1))
                }
            };
            stack.push(Frame {
                entries: child_entries,
                pending_key: Some(key),
            });
            expect_brace = true;
        }
        index += 1;
    }

    if stack.len() != 1 {
        return Err("VDF | Parse: Open parentheses somewhere".to_owned());
    }
    Ok(Value::Object(
        stack
            .pop()
            .ok_or_else(|| "VDF | Parse: Invalid syntax".to_owned())?
            .entries,
    ))
}

/// Steam's `loginusers.vdf` preference as the Node reader sees it: first `users` entry in JavaScript property order
/// whose `MostRecent` stringifies to `"1"`, then accept the key only if it is decimal digits.
pub fn most_recent_login_user(contents: &str) -> Option<String> {
    let parsed = parse_vdf(contents).ok()?;
    let Value::Object(users) = parsed.get("users")? else {
        return None;
    };
    for (key, user) in js_object_values(users) {
        let Value::Object(properties) = user else {
            continue;
        };
        let Some(value) = properties
            .iter()
            .find(|(name, _)| name == "MostRecent")
            .map(|(_, value)| value)
        else {
            continue;
        };
        if js_string(value) == "1" {
            return key
                .chars()
                .all(|c| c.is_ascii_digit())
                .then(|| key.to_owned());
        }
    }
    None
}

/// Parses the per-app Workshop VDF into its ordered, usable records. Seconds stay finite here because JSON cannot
/// represent Infinity; the caller applies the original JavaScript `* 1000` after deserialization.
pub fn workshop_subscription_seconds(contents: &str) -> Vec<(String, f64)> {
    let Ok(parsed) = parse_vdf(contents) else {
        return Vec::new();
    };
    let Some(Value::Object(subscribed_files)) = parsed.get("subscribedfiles") else {
        return Vec::new();
    };
    let mut result: Vec<(String, f64)> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for (_, value) in js_object_values(subscribed_files) {
        if !matches!(value, Value::Object(_)) {
            continue;
        }
        let workshop_id = match value.get("publishedfileid") {
            None | Some(Value::Null | Value::Undefined) => String::new(),
            Some(value) => js_string(value),
        };
        if workshop_id.is_empty() || !workshop_id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let seconds = value
            .get("time_subscribed")
            .and_then(js_number)
            .unwrap_or(f64::NAN);
        if seconds.is_finite() && seconds > 0.0 {
            if let Some(position) = positions.get(&workshop_id).copied() {
                result[position].1 = seconds;
            } else {
                positions.insert(workshop_id.clone(), result.len());
                result.push((workshop_id, seconds));
            }
        }
    }
    result
}

/// Enumerates object entries like JavaScript: canonical array-index keys ascending, then other keys in insertion order.
fn js_object_values(entries: &[(String, Value)]) -> Vec<(&str, &Value)> {
    let mut indexed = Vec::new();
    let mut other = Vec::new();
    for (position, (key, value)) in entries.iter().enumerate() {
        if let Some(index) = is_js_array_index(key) {
            indexed.push((index, position, key.as_str(), value));
        } else {
            other.push((position, key.as_str(), value));
        }
    }
    indexed.sort_by_key(|(index, _, _, _)| *index);
    indexed
        .into_iter()
        .map(|(_, _, key, value)| (key, value))
        .chain(other.into_iter().map(|(_, key, value)| (key, value)))
        .collect()
}

fn js_string(value: &Value) -> String {
    match value {
        Value::Object(_) => "[object Object]".to_owned(),
        Value::String(value) => value.clone(),
        Value::Number(value) => crate::js::number_to_string(*value),
        Value::Bool(value) => value.to_string(),
        Value::Null => "null".to_owned(),
        Value::Undefined => "undefined".to_owned(),
    }
}

fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Object(_) | Value::Undefined => None,
        Value::String(value) => parse_js_number(value),
        Value::Number(value) => Some(*value),
        Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
        Value::Null => Some(0.0),
    }
}

impl Frame {
    fn entries_get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    fn entries_set(&mut self, key: String, value: Value) {
        if let Some((_, old_value)) = self.entries.iter_mut().find(|(name, _)| name == &key) {
            *old_value = value;
        } else {
            self.entries.push((key, value));
        }
    }
}

fn is_js_array_index(key: &str) -> Option<u32> {
    let parsed = key.parse::<u32>().ok()?;
    (parsed != u32::MAX && parsed.to_string() == key).then_some(parsed)
}

/// `appid` as `String(AppState.appid)` would give it, and `installdir` when it is a string, of an `appmanifest_*.acf`.
pub fn parse_app_manifest(contents: &str) -> Result<(Option<String>, Option<String>), String> {
    let parsed = parse_vdf(contents)?;
    let state = parsed.get("AppState");
    let app_id = state.and_then(|state| state.get("appid")).and_then(|value| match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(crate::js::number_to_string(*number)),
        _ => None,
    });
    let install_dir = state.and_then(|state| state.get("installdir")).and_then(|value| match value {
        Value::String(text) => Some(text.clone()),
        _ => None,
    });
    Ok((app_id, install_dir))
}

/// Extracts Steam library paths in the same property order as `Object.entries`.
/// The caller preserves the install root as the first search candidate.
pub fn parse_library_folders(contents: &str) -> Result<Vec<String>, String> {
    let parsed = parse_vdf(contents)?;
    let Some(Value::Object(entries)) = parsed.get("libraryfolders") else {
        return Ok(Vec::new());
    };
    let mut indexed = Vec::new();
    let mut other = Vec::new();
    for (position, (key, value)) in entries.iter().enumerate() {
        if !key.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let path = match value {
            Value::String(path) => Some(path.as_str()),
            Value::Object(_) => match value.get("path") {
                None | Some(Value::Bool(false) | Value::Null | Value::Undefined) => None,
                Some(Value::Number(number)) if *number == 0.0 => None,
                Some(Value::String(path)) => Some(path.as_str()),
                Some(_) => return Err("VDF library path is not a string".to_owned()),
            },
            Value::Null | Value::Undefined => {
                return Err("VDF library entry has no path property".to_owned())
            }
            _ => None,
        };
        let Some(path) = path.filter(|path| !path.is_empty()) else {
            continue;
        };
        let normalized = path.replace("\\\\", "\\").replace("//", "/");
        if let Some(index) = is_js_array_index(key) {
            indexed.push((index, position, normalized));
        } else {
            other.push((position, normalized));
        }
    }
    indexed.sort_by_key(|(index, _, _)| *index);
    other.sort_by_key(|(position, _)| *position);
    Ok(indexed
        .into_iter()
        .map(|(_, _, path)| path)
        .chain(other.into_iter().map(|(_, path)| path))
        .collect())
}

fn to_json(value: &Value) -> serde_json::Value {
    match value {
        Value::Object(entries) => {
            let mut object = serde_json::Map::new();
            for (key, value) in entries {
                if !matches!(value, Value::Undefined) {
                    object.insert(key.clone(), to_json(value));
                }
            }
            serde_json::Value::Object(object)
        }
        Value::String(value) => serde_json::Value::String(value.clone()),
        Value::Number(value) if value.is_finite() => serde_json::Number::from_f64(*value)
            .map(serde_json::Value::Number)
            .unwrap_or(serde_json::Value::Null),
        Value::Number(_) | Value::Undefined | Value::Null => serde_json::Value::Null,
        Value::Bool(value) => serde_json::Value::Bool(*value),
    }
}

/// Returns a JSON envelope so TS can distinguish a missing property (JS
/// `undefined`) from a present `null` value.
pub fn parse_last_updated(contents: &str) -> Result<String, String> {
    let parsed = parse_vdf(contents)?;
    let Some(value) = parsed
        .get("AppState")
        .and_then(|state| state.get("LastUpdated"))
    else {
        return Ok(r#"{"found":false}"#.to_owned());
    };
    if matches!(value, Value::Undefined) {
        return Ok(r#"{"found":false}"#.to_owned());
    }
    match value {
        Value::Number(value) if *value == 0.0 && value.is_sign_negative() => {
            return Ok(r#"{"found":true,"specialNumber":"-0"}"#.to_owned());
        }
        Value::Number(value) if !value.is_finite() => {
            return Ok(format!(
                r#"{{"found":true,"specialNumber":"{}"}}"#,
                crate::js::number_to_string(*value)
            ));
        }
        _ => {}
    }
    let json_value = to_json(value);
    serde_json::to_string(&serde_json::json!({"found": true, "value": json_value}))
        .map_err(|error| error.to_string())
}

/// Applies the source's registry key precedence and exact value-name lookup.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_goldens_match_node_steam_vdf() {
        // Captured from @node-steam/vdf 2.2.0 before the Rust implementation.
        let cases = [
            (
                "legacy numeric-key ordering",
                "\"libraryfolders\"\n{\n\"10\" \"C:/ten\"\n\"2\" \"D:/two\"\n}\n",
                vec!["D:/two", "C:/ten"],
            ),
            (
                "modern entries, escapes, and comments",
                "// heading\n\"libraryfolders\"\n{\n\"0\"\n{\n\"path\" \"C:\\\\Steam\"\n\"apps\"\n{\n}\n}\n}\n",
                vec!["C:\\Steam"],
            ),
            (
                "block comments and quoted escapes stay literal",
                "/* heading */\n\"libraryfolders\"\n{\n\"0\" \"C:\\\\Steam\\\\Games\"\n}\n",
                vec!["C:\\Steam\\Games"],
            ),
            (
                "BOM is trimmed as ECMAScript whitespace",
                "\u{feff}\"libraryfolders\"\n{\n\"0\" \"X:/Steam\"\n}\n",
                vec!["X:/Steam"],
            ),
            (
                "duplicate nested objects merge and integer keys sort",
                "\"libraryfolders\"\n{\n\"2\" \"two\"\n}\n\"libraryfolders\"\n{\n\"1\" \"one\"\n}\n",
                vec!["one", "two"],
            ),
            (
                "empty value and duplicate key use the last assigned value",
                "\"libraryfolders\"\n{\n\"0\" \"\"\n\"0\" \"second\"\n}\n",
                vec!["second"],
            ),
        ];
        for (name, contents, expected) in cases {
            assert_eq!(parse_library_folders(contents).unwrap(), expected, "{name}");
        }
    }

    #[test]
    fn malformed_and_bom_vdf_fail_like_the_typescript_parser() {
        assert!(parse_library_folders("\"libraryfolders\"\n{\n\"0\"\n{\n").is_err());
        assert!(parse_library_folders("\"libraryfolders\" {\n\"0\" \"x\"\n}\n").is_err());
        assert!(parse_library_folders("\"libraryfolders\"\n{\n\"\" \"x\"\n}\n").is_err());
        assert_eq!(
            parse_library_folders("\"libraryfolders\"\n{\n\"0\" \"x\" tail\n}\n").unwrap(),
            vec!["x"]
        );
        assert!(
            parse_library_folders("\"libraryfolders\"\n{\n\"0\"\n{\n\"path\" 123\n}\n}\n").is_err()
        );
        assert!(parse_library_folders("\"libraryfolders\"\n{\n\"0\" \"unterminated\n}\n").is_err());
        assert!(parse_library_folders(
            "\"libraryfolders\"\n{\n\"0\" \"valid\"\n\"1\" \"null\"\n}\n"
        )
        .is_err());
        assert!(parse_library_folders(
            "\"libraryfolders\"\n{\n\"0\" \"valid\"\n\"1\" \"undefined\"\n}\n"
        )
        .is_err());
    }

    #[test]
    fn last_updated_preserves_js_scalar_types_and_missing() {
        assert_eq!(
            parse_last_updated("\"AppState\"\n{\n\"LastUpdated\" 123\n}\n").unwrap(),
            r#"{"found":true,"value":123.0}"#
        );
        assert_eq!(
            parse_last_updated("\"AppState\"\n{\n\"LastUpdated\" \"null\"\n}\n").unwrap(),
            r#"{"found":true,"value":null}"#
        );
        assert_eq!(
            parse_last_updated("\"AppState\"\n{\n\"LastUpdated\" false\n}\n").unwrap(),
            r#"{"found":true,"value":false}"#
        );
        assert_eq!(
            parse_last_updated("\"AppState\"\n{\n}\n").unwrap(),
            r#"{"found":false}"#
        );
    }

    #[test]
    fn last_updated_number_coercion_matches_node_steam_vdf_goldens() {
        // Captured from @node-steam/vdf 2.2.0; specialNumber is decoded with Number() in TS.
        let cases = [
            ("NaN", r#"{"found":true,"value":"NaN"}"#),
            ("Inf", r#"{"found":true,"value":"Inf"}"#),
            ("Infinity", r#"{"found":true,"specialNumber":"Infinity"}"#),
            ("-Infinity", r#"{"found":true,"specialNumber":"-Infinity"}"#),
            ("0o10", r#"{"found":true,"value":8.0}"#),
            ("  ", r#"{"found":true,"value":0.0}"#),
            (" 12 ", r#"{"found":true,"value":12.0}"#),
            (" 12a ", r#"{"found":true,"value":" 12a "}"#),
            ("1e-8", r#"{"found":true,"value":1e-8}"#),
            ("-0", r#"{"found":true,"specialNumber":"-0"}"#),
            ("", r#"{"found":true,"value":""}"#),
        ];
        for (raw, expected) in cases {
            let input = format!("\"AppState\"\n{{\n\"LastUpdated\" \"{raw}\"\n}}\n");
            let got: serde_json::Value =
                serde_json::from_str(&parse_last_updated(&input).unwrap()).unwrap();
            let expected: serde_json::Value = serde_json::from_str(expected).unwrap();
            assert_eq!(got, expected, "{raw:?}");
        }
    }

    #[test]
    fn workshop_vdf_selection_and_values_match_javascript_property_order() {
        let login = r#""users"
{
  "other"
  {
    "MostRecent" "1"
  }
  "10"
  {
    "MostRecent" "1"
  }
  "2"
  {
    "MostRecent" "1"
  }
  "01"
  {
    "MostRecent" "1"
  }
}
"#;
        assert_eq!(most_recent_login_user(login).as_deref(), Some("2"));
        #[derive(serde::Deserialize)]
        struct Case {
            name: String,
            contents: String,
            expected: Vec<(String, f64)>,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../test/fixtures/steamWorkshop/subscriptionCases.json"
        ))
        .unwrap();
        for case in cases {
            assert_eq!(
                workshop_subscription_seconds(&case.contents),
                case.expected,
                "{}",
                case.name
            );
        }
    }
}
