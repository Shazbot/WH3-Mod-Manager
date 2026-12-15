//! Language defaults. The renderer owns the translations (i18next in the renderer); Rust only knows which languages exist
//! and which one to start with.

/// `SupportedLanguages` of `supportedGames.ts`.
pub const SUPPORTED_LANGUAGES: &[&str] = &["en", "fr", "de", "es", "ru", "pl", "pt", "tr", "zh", "ja", "ko"];

pub fn is_supported(language: &str) -> bool {
    SUPPORTED_LANGUAGES.contains(&language)
}

/// The language for an OS locale (`en-US`, `de_DE.UTF-8`): its primary subtag when supported, else English.
pub fn default_language(os_locale: Option<&str>) -> String {
    let primary = os_locale.and_then(|locale| locale.split(['-', '_', '.']).next()).unwrap_or("");
    if is_supported(primary) { primary.to_owned() } else { "en".to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_subtag_decides() {
        assert_eq!(default_language(Some("en-US")), "en");
        assert_eq!(default_language(Some("de-DE")), "de");
        assert_eq!(default_language(Some("pt-BR")), "pt");
        assert_eq!(default_language(Some("zh-Hans-CN")), "zh");
        assert_eq!(default_language(Some("ja_JP.UTF-8")), "ja");
        assert_eq!(default_language(Some("sv-SE")), "en");
        assert_eq!(default_language(Some("")), "en");
        assert_eq!(default_language(None), "en");
    }
}
