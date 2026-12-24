//! `util.inspect(value, { depth: null, compact: false })` for JSON values: the CLI's text output.
use std::fmt::Write as _;

use whmm_automation::Value;

const BREAK_LENGTH: usize = 128;
const MAX_ARRAY: usize = 100;
const MAX_STRING: usize = 10_000;

pub fn inspect(value: &Value, colors: bool) -> String {
    let mut out = String::new();
    Inspector { colors }.value(&mut out, value, 0);
    out
}

struct Inspector {
    colors: bool,
}

impl Inspector {
    fn styled(&self, out: &mut String, text: &str, color: (u8, u8)) {
        if self.colors {
            let _ = write!(out, "\x1b[{}m{text}\x1b[{}m", color.0, color.1);
        } else {
            out.push_str(text);
        }
    }

    fn value(&self, out: &mut String, value: &Value, indent: usize) {
        match value {
            Value::Null => self.styled(out, "null", (1, 22)),
            Value::Undefined => self.styled(out, "undefined", (90, 39)),
            Value::Bool(flag) => self.styled(out, if *flag { "true" } else { "false" }, (33, 39)),
            Value::Num(number) => {
                let text = if *number == 0.0 && number.is_sign_negative() {
                    "-0".to_string()
                } else {
                    whmm_core::js::number_to_string(*number)
                };
                self.styled(out, &text, (33, 39));
            }
            Value::Str(text) => self.string(out, &text.encode_utf16().collect::<Vec<_>>(), indent),
            Value::Utf16(units) => self.string(out, units, indent),
            Value::Arr(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (index, item) in items.iter().take(MAX_ARRAY).enumerate() {
                    separator(out, index, indent + 2);
                    self.value(out, item, indent + 2);
                }
                if items.len() > MAX_ARRAY {
                    let more = items.len() - MAX_ARRAY;
                    separator(out, MAX_ARRAY, indent + 2);
                    let _ = write!(
                        out,
                        "... {more} more item{}",
                        if more > 1 { "s" } else { "" }
                    );
                }
                close(out, ']', indent);
            }
            Value::Obj(entries) => {
                if entries.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (index, (key, value)) in entries.iter().enumerate() {
                    separator(out, index, indent + 2);
                    let mut letters = key.chars();
                    let identifier = letters
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                        && letters.all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if identifier {
                        out.push_str(key);
                    } else {
                        self.styled(
                            out,
                            &quote(&key.encode_utf16().collect::<Vec<_>>()),
                            (32, 39),
                        );
                    }
                    out.push_str(": ");
                    self.value(out, value, indent + 2);
                }
                close(out, '}', indent);
            }
        }
    }

    /// A long string is split after its newlines.
    fn string(&self, out: &mut String, units: &[u16], indent: usize) {
        let shown = &units[..units.len().min(MAX_STRING)];
        if shown.len() > 16 && shown.len() > BREAK_LENGTH.saturating_sub(indent + 4) {
            for (index, line) in shown.split_inclusive(|unit| *unit == 10).enumerate() {
                if index > 0 {
                    let _ = write!(out, " +\n{:width$}", "", width = indent + 2);
                }
                self.styled(out, &quote(line), (32, 39));
            }
        } else {
            self.styled(out, &quote(shown), (32, 39));
        }
        if units.len() > MAX_STRING {
            let more = units.len() - MAX_STRING;
            let _ = write!(
                out,
                "... {more} more character{}",
                if more > 1 { "s" } else { "" }
            );
        }
    }
}

fn separator(out: &mut String, index: usize, indent: usize) {
    if index > 0 {
        out.push(',');
    }
    let _ = write!(out, "\n{:indent$}", "");
}

fn close(out: &mut String, bracket: char, indent: usize) {
    let _ = write!(out, "\n{:indent$}{bracket}", "");
}

fn quote(units: &[u16]) -> String {
    let has = |c: char| units.contains(&(c as u16));
    let mut quote = '\'';
    if has('\'') {
        if !has('"') {
            quote = '"';
        } else if !has('`') && !units.windows(2).any(|pair| pair == [36, 123]) {
            quote = '`';
        }
    }
    let mut out = String::from(quote);
    for unit in char::decode_utf16(units.iter().copied()) {
        match unit {
            Ok('\u{8}') => out.push_str("\\b"),
            Ok('\t') => out.push_str("\\t"),
            Ok('\n') => out.push_str("\\n"),
            Ok('\u{c}') => out.push_str("\\f"),
            Ok('\r') => out.push_str("\\r"),
            Ok('\\') => out.push_str("\\\\"),
            Ok('\'') if quote == '\'' => out.push_str("\\'"),
            Ok(c) if c < ' ' || ('\u{7f}'..='\u{9f}').contains(&c) => {
                let _ = write!(out, "\\x{:02X}", c as u32);
            }
            Ok(c) => out.push(c),
            Err(lone) => {
                let _ = write!(out, "\\u{:x}", lone.unpaired_surrogate());
            }
        }
    }
    out.push(quote);
    out
}
