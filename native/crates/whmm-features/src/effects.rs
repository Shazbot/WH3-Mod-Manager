//! Effect text helpers shared by skills, tech trees and (later) buildings: ports of `stripLocImgTags`,
//! `getRawEffectLocalization` and `formatEffectLocalization` (`src/skills.ts`).
use crate::visuals::resolve_text_replacements;
use whmm_core::js::{is_js_whitespace, number_to_string};

pub type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

fn is_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// `text.replaceAll(/\[\[img:.*?\]\]\[\[\/img\]\]/gi, "")`: `.` excludes line terminators, lazy.
pub fn strip_loc_img_tags(text: &str) -> String {
    // No `[[img:` (any ASCII case): the scan below copies every character.
    if !text.as_bytes().windows(6).any(|w| w.eq_ignore_ascii_case(b"[[img:")) {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let starts = |at: usize, pat: &str| {
        let p: Vec<char> = pat.chars().collect();
        lower.len() >= at + p.len() && lower[at..at + p.len()] == p[..]
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        if starts(i, "[[img:") {
            let mut j = i + 6;
            while j < chars.len() {
                if starts(j, "]][[/img]]") {
                    i = j + "]][[/img]]".chars().count();
                    continue 'outer;
                }
                if is_terminator(chars[j]) {
                    break;
                }
                j += 1;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// Not core::js `Number`: astral trim, accepts "+-1" and "0x+1", radix literals past u64 give None.
/// `Number(text)` for the values the tables hold. `None` is NaN.
pub fn js_number(text: &str) -> Option<f64> {
    // Not core::js trim: `c as u16` also trims astral characters such as U+12000.
    let t: &str = text.trim_matches(|c: char| is_js_whitespace(c as u16));
    if t.is_empty() {
        return Some(0.0);
    }
    let (sign, body) = match t.as_bytes()[0] {
        b'-' => (-1.0, &t[1..]),
        b'+' => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body == "Infinity" {
        return Some(sign * f64::INFINITY);
    }
    if sign == 1.0 && t.len() == body.len() {
        let radix = match body.get(..2) {
            Some("0x") | Some("0X") => 16,
            Some("0o") | Some("0O") => 8,
            Some("0b") | Some("0B") => 2,
            _ => 0,
        };
        if radix != 0 {
            return u64::from_str_radix(&body[2..], radix)
                .ok()
                .map(|v| v as f64);
        }
    }
    let valid = !body.is_empty()
        && body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
        && body.bytes().any(|b| b.is_ascii_digit());
    if !valid {
        return None;
    }
    body.parse::<f64>().ok().map(|v| sign * v)
}

/// `getRawEffectLocalization`: `effects_description_<key>`, `{{tr:}}` resolved, image tags stripped unless kept;
/// the effect key itself when there is no text.
pub fn get_raw_effect_localization(
    effect_key: &str,
    get: GetLoc<'_>,
    keep_img_tags: bool,
) -> String {
    let Some(localized) =
        get(&format!("effects_description_{effect_key}")).filter(|l| !l.is_empty())
    else {
        return effect_key.to_string();
    };
    let mut localized = match resolve_text_replacements(Some(&localized), get) {
        Some(resolved) if !resolved.is_empty() => resolved,
        _ => localized,
    };
    if !keep_img_tags {
        let stripped = strip_loc_img_tags(&localized);
        if !stripped.is_empty() {
            localized = stripped;
        }
    }
    localized
}

/// JS `String#replace(string, string)`: the first occurrence only.
fn replace_first(text: &str, pattern: &str, replacement: &str) -> String {
    match text.find(pattern) {
        Some(at) => format!(
            "{}{}{}",
            &text[..at],
            replacement,
            &text[at + pattern.len()..]
        ),
        None => text.to_string(),
    }
}

/// `formatEffectLocalization`: `%n%`, `%n` and `%+n` replaced by the effect value.
pub fn format_effect_localization(
    effect_key: &str,
    value: Option<&str>,
    get: GetLoc<'_>,
    keep_img_tags: bool,
) -> String {
    let mut localized = get_raw_effect_localization(effect_key, get, keep_img_tags);
    let Some(value) = value.filter(|v| {
        // Not core::js trim: `c as u16` also trims astral characters such as U+12000.
        !v.trim_matches(|c: char| is_js_whitespace(c as u16))
            .is_empty()
    }) else {
        return localized;
    };
    let Some(number) = js_number(value).filter(|n| !n.is_nan()) else {
        return localized;
    };
    let text = number_to_string(number);
    localized = replace_first(&localized, "%n%", &format!("{text}%"));
    localized = replace_first(&localized, "%n", &text);
    let plus = if number > 0.0 { "+" } else { "" };
    replace_first(&localized, "%+n", &format!("{plus}{text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(key: &str) -> Option<String> {
        match key {
            "effects_description_a" => Some("Gain %n% [[img:x]][[/img]]speed".into()),
            "effects_description_b" => Some("Recruit %n units, %+n".into()),
            "effects_description_c" => Some("{{tr:t}} %+n".into()),
            "ui_text_replacements_localised_text_t" => Some("Tr".into()),
            _ => None,
        }
    }

    #[test]
    fn strips_img_tags_lazily_and_case_insensitively() {
        assert_eq!(
            strip_loc_img_tags("a[[IMG:x]][[/Img]]b[[img:y]][[/img]]c"),
            "abc"
        );
        assert_eq!(
            strip_loc_img_tags("a[[img:x\n]][[/img]]b"),
            "a[[img:x\n]][[/img]]b"
        );
    }

    #[test]
    fn formats_values_like_the_typescript() {
        assert_eq!(
            format_effect_localization("a", Some("5.000"), &loc, false),
            "Gain 5% speed"
        );
        assert_eq!(
            format_effect_localization("a", Some("5"), &loc, true),
            "Gain 5% [[img:x]][[/img]]speed"
        );
        assert_eq!(
            format_effect_localization("b", Some("-3"), &loc, false),
            "Recruit -3 units, -3"
        );
        assert_eq!(
            format_effect_localization("b", Some("2"), &loc, false),
            "Recruit 2 units, +2"
        );
        assert_eq!(
            format_effect_localization("c", Some("1"), &loc, false),
            "Tr +1"
        );
        assert_eq!(
            format_effect_localization("b", Some("  "), &loc, false),
            "Recruit %n units, %+n"
        );
        assert_eq!(
            format_effect_localization("b", Some("abc"), &loc, false),
            "Recruit %n units, %+n"
        );
        assert_eq!(
            format_effect_localization("zz", Some("1"), &loc, false),
            "zz"
        );
    }

    #[test]
    fn js_number_cases() {
        assert_eq!(js_number(" 12 "), Some(12.0));
        assert_eq!(js_number(""), Some(0.0));
        assert_eq!(js_number("1e3"), Some(1000.0));
        assert_eq!(js_number("0x10"), Some(16.0));
        assert_eq!(js_number("-Infinity"), Some(f64::NEG_INFINITY));
        assert_eq!(js_number("nan"), None);
        assert_eq!(js_number("1.2.3"), None);
    }
}
