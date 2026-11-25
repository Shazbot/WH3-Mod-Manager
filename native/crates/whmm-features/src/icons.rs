//! Icon path to pack resolution shared by skills and (later) tech trees, and the asset URL of an icon.
//!
//! `loadIconsFromPacks` reads the vanilla icon packs and then the enabled mods, each pack overwriting what the packs
//! before it gave for a path, so the LAST pack holding a file wins and mods come after vanilla. The plan here is that
//! outcome without reading any bytes: per path, the pack that wins. Electron main reads the bytes from those packs.
use serde::Serialize;
use std::collections::HashSet;

/// One icon to read: `path` (the pack path the TypeScript record is keyed by) out of the pack at `pack_path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IconLoad {
    pub path: String,
    pub pack_path: String,
}

/// The lower cased `\`-separated form pack files are compared in.
pub fn normalize_icon_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// The files of one enabled mod (normalised paths).
#[derive(Debug, Clone, Default)]
pub struct ModIconFiles {
    pub pack_path: String,
    files: HashSet<String>,
}

impl ModIconFiles {
    pub fn new<'a>(pack_path: &str, files: impl IntoIterator<Item = &'a str>) -> Self {
        ModIconFiles {
            pack_path: pack_path.to_string(),
            files: files.into_iter().map(normalize_icon_path).collect(),
        }
    }

    pub fn contains(&self, normalized_path: &str) -> bool {
        self.files.contains(normalized_path)
    }
}

/// Answers which pack wins for an icon path. `vanilla` is the vanilla pack index (the pack path that wins, if any);
/// `mods` are the enabled mods from the lowest to the highest priority.
pub struct IconLocator<'a> {
    pub vanilla: &'a dyn Fn(&str) -> Option<String>,
    pub mods: &'a [ModIconFiles],
}

impl IconLocator<'_> {
    pub fn locate(&self, path: &str) -> Option<String> {
        let normalized = normalize_icon_path(path);
        self.mods
            .iter()
            .rev()
            .find(|m| m.contains(&normalized))
            .map(|m| m.pack_path.clone())
            .or_else(|| (self.vanilla)(path))
    }

    /// The load plan for `paths` (first-seen order, duplicates dropped, paths no pack holds left out).
    pub fn plan(&self, paths: &[String]) -> Vec<IconLoad> {
        let mut seen = HashSet::new();
        paths
            .iter()
            .filter(|p| seen.insert(normalize_icon_path(p)))
            .filter_map(|p| {
                self.locate(p).map(|pack_path| IconLoad {
                    path: p.clone(),
                    pack_path,
                })
            })
            .collect()
    }
}

const ASSET_SCHEME: &str = "whmm";
const ICON_HOST: &str = "icon";

/// `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `iconAssetUrl(generation, iconPath)`.
pub fn icon_asset_url(generation: u32, icon_path: &str) -> String {
    format!(
        "{ASSET_SCHEME}://{ICON_HOST}/{generation}/{}",
        encode_uri_component(&normalize_icon_path(icon_path))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_win_over_vanilla_and_the_highest_priority_mod_wins() {
        let vanilla = |p: &str| (p.contains("skills")).then(|| "data\\vanilla_b.pack".to_string());
        let mods = [
            ModIconFiles::new("mods\\low.pack", ["UI/Campaign UI/Skills/a.png", "ui\\x.png"]),
            ModIconFiles::new("mods\\high.pack", ["ui\\campaign ui\\skills\\A.PNG"]),
        ];
        let locator = IconLocator { vanilla: &vanilla, mods: &mods };
        let plan = locator.plan(&[
            "ui\\campaign ui\\skills\\a.png".to_string(),
            "ui\\campaign ui\\skills\\b.png".to_string(),
            "ui\\x.png".to_string(),
            "ui\\missing.png".to_string(),
            "UI\\X.PNG".to_string(),
        ]);
        let got: Vec<(&str, &str)> = plan.iter().map(|l| (l.path.as_str(), l.pack_path.as_str())).collect();
        assert_eq!(
            got,
            [
                ("ui\\campaign ui\\skills\\a.png", "mods\\high.pack"),
                ("ui\\campaign ui\\skills\\b.png", "data\\vanilla_b.pack"),
                ("ui\\x.png", "mods\\low.pack"),
            ]
        );
    }

    #[test]
    fn asset_url_encodes_like_encode_uri_component() {
        assert_eq!(
            icon_asset_url(3, "UI\\Campaign UI\\skills\\a b.png"),
            "whmm://icon/3/ui%5Ccampaign%20ui%5Cskills%5Ca%20b.png"
        );
        assert_eq!(icon_asset_url(0, "ui/é(1)!.png"), "whmm://icon/0/ui%5C%C3%A9(1)!.png");
    }
}
