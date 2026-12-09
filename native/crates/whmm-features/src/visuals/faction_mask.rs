//! The pure part of `getUnitPainterFactionMaskBindings` (`src/ipcMainListeners.ts`): the dedupe key of a
//! base-colour/mask pair, the preview texture names and their hash input. The walk over the assets and the mask URL
//! (it needs a session id) come with the session code; this returns the mask path.
use serde::Serialize;
use whmm_core::js::lower;
use whmm_core::sha256::sha256_hex;

use super::dependencies::normalize_pack_file_path_key;
use super::js_trim;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FactionMaskBinding {
    /// `key(base) NUL key(mask)`: a pair is bound once.
    #[serde(skip)]
    pub binding_key: String,
    pub base_colour_source_path: String,
    pub base_colour_preview_file_names: [String; 2],
    #[serde(skip)]
    pub mask_path: String,
}

/// The last path segment without its last extension; `texture` when nothing is left (`/\.[^.]+$/` on the last
/// `[\\/]` segment).
fn texture_stem(base_path: &str) -> String {
    let segment = base_path.rsplit(['\\', '/']).next().unwrap_or("");
    let stem = match segment.rfind('.') {
        Some(dot) if dot + 1 < segment.len() => &segment[..dot],
        _ => segment,
    };
    if stem.is_empty() {
        "texture".to_string()
    } else {
        stem.to_string()
    }
}

/// The binding of a material whose faction base colour and mask paths are both known.
pub fn faction_mask_binding(base_path: &str, mask_path: &str) -> FactionMaskBinding {
    let binding_key =
        format!("{}\0{}", normalize_pack_file_path_key(base_path), normalize_pack_file_path_key(mask_path));
    let normalized_base_path = lower(js_trim(&base_path.replace('\\', "/")));
    let stem = texture_stem(base_path);
    let cache_key = format!("{normalized_base_path}|default|False|ktx2|srgb=True");
    let hash = sha256_hex(format!("{normalized_base_path}|{cache_key}").as_bytes());
    FactionMaskBinding {
        binding_key,
        base_colour_source_path: base_path.to_string(),
        base_colour_preview_file_names: [format!("{stem}_{}.ktx2", &hash[..10]), format!("{stem}.ktx2")],
        mask_path: mask_path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_names_and_key() {
        // The golden's value for this pair (S17-0): the hash input is "<n>|<n>|default|False|ktx2|srgb=True".
        let b = faction_mask_binding(
            "variantmeshes\\wm_tex\\wm_unit_base_colour.dds",
            "Variantmeshes/WM_TEX/wm_unit_mask.dds",
        );
        assert_eq!(
            b.base_colour_preview_file_names,
            ["wm_unit_base_colour_15c03a1d8e.ktx2".to_string(), "wm_unit_base_colour.ktx2".to_string()]
        );
        assert_eq!(
            b.binding_key,
            "variantmeshes\\wm_tex\\wm_unit_base_colour.dds\0variantmeshes\\wm_tex\\wm_unit_mask.dds"
        );
        assert_eq!(b.mask_path, "Variantmeshes/WM_TEX/wm_unit_mask.dds");
        assert_eq!(b.base_colour_source_path, "variantmeshes\\wm_tex\\wm_unit_base_colour.dds");
    }

    #[test]
    fn stem_drops_only_the_last_extension() {
        let stem = |p: &str| faction_mask_binding(p, "m.dds").base_colour_preview_file_names[1].clone();
        assert_eq!(stem("a\\b.c.dds"), "b.c.ktx2");
        assert_eq!(stem("a/b"), "b.ktx2");
        assert_eq!(stem(".dds"), "texture.ktx2");
        assert_eq!(stem("a\\"), "texture.ktx2");
        assert_eq!(stem("a\\b."), "b..ktx2");
    }

    #[test]
    fn the_hash_uses_the_trimmed_lower_cased_slash_path() {
        let names = |p: &str| faction_mask_binding(p, "m").base_colour_preview_file_names[0].clone();
        let hash = |name: String| name.rsplit_once('_').unwrap().1.to_string();
        // Same normalized hash input, different stems.
        assert_eq!(hash(names("a/b/Tex.dds")), hash(names("  A\\B\\tex.DDS ")));
        assert_ne!(hash(names("a/b/Tex.dds")), hash(names("a/b/Tex2.dds")));
    }
}
