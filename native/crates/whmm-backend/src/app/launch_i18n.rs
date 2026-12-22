//! The main-process translations of the launch (`i18n.t` in `src/ipcMainListeners.ts`): 16 keys, `{{var}}`
//! interpolation and the plural forms, over the table `build.rs` generates from `locales/*/translation.json`.
//!
//! Mirrors what i18next 23 does with the options of `src/configs/i18next.config.ts` (`escapeValue: false`, fallback
//! language `en`): a plural key is looked up as `<key>_<category>`, then as `<key>`; a language without the entry falls
//! back to English, looked up the same way with English's own plural category; an unknown key is returned as is. A
//! variable that was not supplied stays as `{{name}}`, and inserted values are never interpolated again.
//! `test/launchI18nGolden.node.test.ts` checks i18next against `test/launch-baseline/launch-i18n-golden.json`; the test
//! below checks this module against the same file.

include!(concat!(env!("OUT_DIR"), "/launch_i18n.rs"));

/// The CLDR cardinal plural category of `count` for `language` (the integer rules; counts here are whole numbers).
pub fn plural_category(language: &str, count: u64) -> &'static str {
    let n = count;
    match language {
        "ja" | "ko" | "zh" => "other",
        "fr" | "pt" => {
            if n <= 1 {
                "one"
            } else if n != 0 && n.is_multiple_of(1_000_000) {
                "many"
            } else {
                "other"
            }
        }
        "es" => {
            if n == 1 {
                "one"
            } else if n != 0 && n.is_multiple_of(1_000_000) {
                "many"
            } else {
                "other"
            }
        }
        "ru" => {
            let (m10, m100) = (n % 10, n % 100);
            if m10 == 1 && m100 != 11 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        "pl" => {
            let (m10, m100) = (n % 10, n % 100);
            if n == 1 {
                "one"
            } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                "few"
            } else {
                "many"
            }
        }
        // en, de, tr
        _ => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

fn table(language: &str) -> Option<&'static [(&'static str, &'static str)]> {
    LAUNCH_I18N
        .iter()
        .find(|(name, _)| *name == language)
        .map(|(_, entries)| *entries)
}

fn entry(language: &str, key: &str) -> Option<&'static str> {
    table(language)?
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, text)| *text)
}

fn lookup(language: &str, key: &str, count: Option<u64>) -> Option<&'static str> {
    if let Some(count) = count {
        let plural = format!("{key}_{}", plural_category(language, count));
        if let Some(text) = entry(language, &plural) {
            return Some(text);
        }
    }
    entry(language, key)
}

/// `{{name}}` (spaces allowed inside the braces) replaced by the value of `name`, or "" when absent. Values are inserted
/// verbatim and not scanned again.
fn interpolate(template: &str, vars: &[(&str, String)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                match vars.iter().find(|(var, _)| *var == name) {
                    Some((_, value)) => out.push_str(value),
                    // A variable that was not supplied stays as written (`skipOnVariables`).
                    None => out.push_str(&rest[start..start + 2 + end + 2]),
                }
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// `i18n.t(key, vars)` for the language `language` (`en` when unknown). `count` selects the plural form and is also
/// available as `{{count}}`.
#[allow(dead_code)] // The staging and optimizer messages arrive with T6a4; the launch core only has the table.
pub fn translate(language: &str, key: &str, count: Option<u64>, vars: &[(&str, String)]) -> String {
    let language = if table(language).is_some() {
        language
    } else {
        "en"
    };
    let text = lookup(language, key, count).or_else(|| {
        if language == "en" {
            None
        } else {
            lookup("en", key, count)
        }
    });
    let Some(text) = text else {
        return key.to_owned();
    };
    let mut all: Vec<(&str, String)> = vars.to_vec();
    if let Some(count) = count {
        all.push(("count", count.to_string()));
    }
    interpolate(text, &all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn golden() -> serde_json::Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../test/launch-baseline/launch-i18n-golden.json");
        serde_json::from_slice(&std::fs::read(path).expect("launch-i18n-golden.json"))
            .expect("golden JSON")
    }

    #[test]
    fn output_matches_i18next_for_every_language() {
        let golden = golden();
        let cases = golden["cases"].as_array().expect("cases");
        assert!(
            cases.len() > 500,
            "golden is unexpectedly small: {}",
            cases.len()
        );
        let mut languages = std::collections::BTreeSet::new();
        for case in cases {
            let language = case["lng"].as_str().unwrap();
            languages.insert(language.to_owned());
            let key = case["key"].as_str().unwrap();
            let count = case["count"].as_u64();
            let vars: Vec<(&str, String)> = case["vars"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str().unwrap().to_owned()))
                .collect();
            let actual = translate(language, key, count, &vars);
            assert_eq!(
                actual,
                case["expected"].as_str().unwrap(),
                "{language} {key} count={count:?} vars={vars:?}"
            );
        }
        assert_eq!(languages.len(), 11);
    }

    #[test]
    fn the_table_covers_every_key_in_every_language_and_uses_plain_placeholders() {
        assert_eq!(LAUNCH_I18N.len(), 11);
        for (language, entries) in LAUNCH_I18N {
            // 21 plain keys plus the one/other pair of the plural key.
            assert_eq!(entries.len(), 23, "{language}");
            for (key, text) in *entries {
                let mut rest = *text;
                while let Some(start) = rest.find("{{") {
                    let end = rest[start..]
                        .find("}}")
                        .unwrap_or_else(|| panic!("{language} {key}: unclosed placeholder"));
                    let name = &rest[start + 2..start + end];
                    assert!(
                        name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                        "{language} {key}: {name:?}"
                    );
                    rest = &rest[start + end + 2..];
                }
            }
        }
    }

    #[test]
    fn inserted_values_are_not_interpolated_again_and_missing_values_stay() {
        assert_eq!(
            translate(
                "en",
                "automaticWorkshopStagingFailed",
                None,
                &[("error", "{{error}} $t(x)".into())]
            ),
            "Could not prepare Workshop mods for launch: {{error}} $t(x)"
        );
        assert_eq!(
            translate("en", "automaticWorkshopStagingFailed", None, &[]),
            "Could not prepare Workshop mods for launch: {{error}}"
        );
        assert_eq!(translate("en", "noSuchKey", None, &[]), "noSuchKey");
        assert_eq!(
            translate("xx", "optimizeNowUpToDate", None, &[]),
            "All enabled mods are already optimized"
        );
    }
}
