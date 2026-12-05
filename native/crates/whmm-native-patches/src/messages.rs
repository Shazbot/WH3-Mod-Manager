//! `nativePatchUserMessage` (`src/nativePatches/messages.ts`): the toast text of a patch outcome.
use crate::failure::NativePatchIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Skipped,
    Stopped,
    Unknown,
}

/// The last `/` or `\` separated part of a path (`path.split(/[\\/]/).pop()`).
fn last_part(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or("")
}

/// A JavaScript `trim()` followed by the "is it empty" test the `||` chain uses.
fn non_empty(text: &str) -> Option<String> {
    let trimmed = crate::jsx::js_trim(text);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

pub fn native_patch_user_message(packages: &[NativePatchIdentity], outcome: Outcome) -> String {
    let mut names: Vec<String> = Vec::new();
    for item in packages {
        let name = item
            .source_mod_name
            .as_deref()
            .and_then(non_empty)
            .or_else(|| item.source_pack_path.as_deref().map(last_part).filter(|part| !part.is_empty()).map(str::to_string))
            .or_else(|| item.package_name.as_deref().and_then(non_empty));
        if let Some(name) = name {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let subject = if names.is_empty() { "A mod".to_string() } else { names.iter().map(|name| format!("\u{201c}{name}\u{201d}")).collect::<Vec<_>>().join(", ") };
    match outcome {
        Outcome::Skipped => format!("{subject}: a game patch couldn't be applied. Continuing without this patch. Try updating the mod."),
        Outcome::Unknown => format!("{subject}: game patching couldn't finish. Close the game if it is running, then update or disable the mod and try again."),
        Outcome::Stopped => format!("{subject}: a game patch couldn't be applied. The game wasn't started. Update or disable the mod and try again."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(mod_name: Option<&str>, pack_path: Option<&str>, name: Option<&str>) -> NativePatchIdentity {
        NativePatchIdentity { package_id: "p".into(), package_name: name.map(str::to_string), source_pack_path: pack_path.map(str::to_string), source_mod_name: mod_name.map(str::to_string) }
    }

    #[test]
    fn names_use_the_mod_then_the_pack_file_then_the_package_and_curly_quotes() {
        let packages = [identity(Some("  Mod A "), Some("C:\\x\\a.pack"), None), identity(Some(" "), Some("C:\\x\\b.pack"), None), identity(None, None, Some("Pkg C")), identity(Some("Mod A"), None, None)];
        assert_eq!(
            native_patch_user_message(&packages, Outcome::Skipped),
            "\u{201c}Mod A\u{201d}, \u{201c}b.pack\u{201d}, \u{201c}Pkg C\u{201d}: a game patch couldn't be applied. Continuing without this patch. Try updating the mod."
        );
        assert_eq!(native_patch_user_message(&[], Outcome::Stopped), "A mod: a game patch couldn't be applied. The game wasn't started. Update or disable the mod and try again.");
        assert_eq!(native_patch_user_message(&[identity(None, Some(""), None)], Outcome::Unknown), "A mod: game patching couldn't finish. Close the game if it is running, then update or disable the mod and try again.");
    }
}
