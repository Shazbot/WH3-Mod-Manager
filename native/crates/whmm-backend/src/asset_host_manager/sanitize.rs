//! Ports of the sanitizers of `src/wh3AssetHostIpc.ts` (lines 346 to 424), over [`JsValue`] so they see exactly what the
//! renderer sent: `Number.isInteger`, `typeof`, JavaScript `trim` and `toLowerCase`, and the `Map` rule that a later
//! duplicate replaces the value but keeps the first position.
use std::collections::HashMap;

use serde_json::{json, Value};

use super::js::{as_integer, integer_json, js_trim, number_to_js_string, JsValue};

/// `normalizeVisualsModelAssetPath`'s first two messages, then the empty-path one.
pub(crate) const REQUIRES_WINDOWS: &str = "The WH3 model preview host currently requires Windows.";
pub(crate) const WH3_ONLY: &str = "3D model previews currently support Total War: WARHAMMER III only.";
pub(crate) const NO_ASSET_PATH: &str = "No model asset path was provided.";
/// What `assetPath?.trim()` throws for a value that is neither a string nor nullish; it is raised outside the
/// handler's `try`, so the whole call rejects.
pub(crate) const TRIM_NOT_A_FUNCTION: &str = "assetPath?.trim is not a function";

/// The batch cap of `sanitizeVariantSelectionBatch`.
pub(crate) const MAX_BATCH_ITEMS: usize = 100;

pub(crate) enum AssetPath {
    Ok(String),
    /// `{success:false, error}`.
    Failure(String),
    /// The call rejects with this message.
    Throws(String),
}

/// `normalizeVisualsModelAssetPath`: platform, then game, then the trimmed path.
pub(crate) fn normalize_asset_path(windows: bool, game: &str, asset_path: &JsValue) -> AssetPath {
    if !windows {
        return AssetPath::Failure(REQUIRES_WINDOWS.to_string());
    }
    if game != "wh3" {
        return AssetPath::Failure(WH3_ONLY.to_string());
    }
    match asset_path {
        JsValue::Undefined | JsValue::Null => AssetPath::Failure(NO_ASSET_PATH.to_string()),
        JsValue::String(text) => {
            let trimmed = js_trim(text);
            if trimmed.is_empty() {
                AssetPath::Failure(NO_ASSET_PATH.to_string())
            } else {
                AssetPath::Ok(trimmed.to_string())
            }
        }
        _ => AssetPath::Throws(TRIM_NOT_A_FUNCTION.to_string()),
    }
}

/// An insertion-ordered map with `Map.prototype.set` semantics: a repeated key keeps its first position and takes the
/// last value.
struct OrderedMap<T> {
    index: HashMap<String, usize>,
    entries: Vec<T>,
}

impl<T> OrderedMap<T> {
    fn new() -> Self {
        Self { index: HashMap::new(), entries: Vec::new() }
    }

    fn set(&mut self, key: String, value: T) {
        match self.index.get(&key) {
            Some(position) => self.entries[*position] = value,
            None => {
                self.index.insert(key, self.entries.len());
                self.entries.push(value);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EnabledMod {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) load_order: Option<f64>,
}

/// `sanitizeEnabledMods`. The adapter builds the pack path list from the sanitized mods before the call (it owns the
/// load-order sort), so the export commands never read mods; this port exists for the adapter contract and its tests.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn sanitize_enabled_mods(value: &JsValue) -> Vec<EnabledMod> {
    let JsValue::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|entry| {
            if !entry.is_object_like() {
                return None;
            }
            let (JsValue::String(name), JsValue::String(path)) = (entry.prop("name")?, entry.prop("path")?) else {
                return None;
            };
            let load_order = entry.prop("loadOrder");
            let load_order = if JsValue::is_present(load_order) {
                let number = as_integer(load_order).filter(|number| *number >= 0.0)?;
                Some(number)
            } else {
                None
            };
            Some(EnabledMod { name: name.clone(), path: path.clone(), load_order })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AnimationSelection {
    pub(crate) path: String,
    /// The reference as the host receives it.
    pub(crate) json: Value,
}

/// `sanitizeAnimationSelections`.
pub(crate) fn sanitize_animation_selections(value: &JsValue) -> Vec<AnimationSelection> {
    let JsValue::Array(items) = value else {
        return Vec::new();
    };
    let mut selections = OrderedMap::new();
    for entry in items {
        if let JsValue::String(text) = entry {
            let path = js_trim(text);
            if !path.is_empty() {
                selections.set(path.to_lowercase(), AnimationSelection { path: path.to_string(), json: json!({"path": path}) });
            }
            continue;
        }
        if !entry.is_object_like() {
            continue;
        }
        let path = match entry.prop("path") {
            Some(JsValue::String(text)) => js_trim(text),
            _ => "",
        };
        if path.is_empty() {
            continue;
        }
        let pack_index = entry.prop("packIndex");
        let mut pack_index_value = None;
        if JsValue::is_present(pack_index) {
            match as_integer(pack_index).filter(|number| *number >= 0.0) {
                Some(number) => pack_index_value = Some(number),
                None => continue,
            }
        }
        let trimmed = |name: &str| match entry.prop(name) {
            Some(JsValue::String(text)) => js_trim(text).to_string(),
            _ => String::new(),
        };
        let (fragment, metadata) = (trimmed("fragmentPath"), trimmed("metadataPath"));
        let mut json = serde_json::Map::new();
        json.insert("path".into(), json!(path));
        if let Some(number) = pack_index_value {
            json.insert("packIndex".into(), integer_json(number));
        }
        json.insert("fragmentPath".into(), if fragment.is_empty() { Value::Null } else { json!(fragment) });
        json.insert("metadataPath".into(), if metadata.is_empty() { Value::Null } else { json!(metadata) });
        let key = [
            path.to_lowercase(),
            pack_index_value.map(number_to_js_string).unwrap_or_default(),
            fragment.to_lowercase(),
            metadata.to_lowercase(),
        ]
        .join("\0");
        selections.set(key, AnimationSelection { path: path.to_string(), json: Value::Object(json) });
    }
    selections.entries
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct VariantSelection {
    pub(crate) slot_path: String,
    pub(crate) choice_index: f64,
}

impl VariantSelection {
    pub(crate) fn to_json(&self) -> Value {
        json!({"slotPath": self.slot_path, "choiceIndex": integer_json(self.choice_index)})
    }
}

/// `sanitizeVariantSelections`: keys are the trimmed slot path, case sensitive.
pub(crate) fn sanitize_variant_selections(value: &JsValue) -> Vec<VariantSelection> {
    sanitize_variant_selections_keyed(value, false)
}

/// The Unit Painter export's variant of [`sanitize_variant_selections`] (Rust path only): the key is the lowercased
/// trimmed slot path, because the project reader rejects case-insensitive repeats. The last entry wins (spelling and
/// choice) at the first entry's position.
pub(crate) fn sanitize_painter_variant_selections(value: &JsValue) -> Vec<VariantSelection> {
    sanitize_variant_selections_keyed(value, true)
}

fn sanitize_variant_selections_keyed(value: &JsValue, case_insensitive: bool) -> Vec<VariantSelection> {
    let JsValue::Array(items) = value else {
        return Vec::new();
    };
    let mut selections = OrderedMap::new();
    for entry in items {
        if !entry.is_object_like() {
            continue;
        }
        let slot_path = match entry.prop("slotPath") {
            Some(JsValue::String(text)) => js_trim(text),
            _ => "",
        };
        let Some(choice_index) = as_integer(entry.prop("choiceIndex")).filter(|number| *number >= 0.0) else {
            continue;
        };
        if slot_path.is_empty() {
            continue;
        }
        let key = if case_insensitive { slot_path.to_lowercase() } else { slot_path.to_string() };
        selections.set(key, VariantSelection { slot_path: slot_path.to_string(), choice_index });
    }
    selections.entries
}

/// `sanitizeVariantSelectionBatch`: the first 100 entries, then the non-objects are dropped.
pub(crate) fn sanitize_variant_selection_batch(value: &JsValue) -> Vec<Vec<VariantSelection>> {
    let JsValue::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_BATCH_ITEMS)
        .filter(|entry| entry.is_object_like())
        .map(|entry| {
            entry
                .prop("variantSelections")
                .map(sanitize_variant_selections)
                .unwrap_or_default()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn js(text: &str) -> JsValue {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn asset_path_checks_run_in_order() {
        let text = js(r#""  a.vmd ""#);
        assert!(matches!(normalize_asset_path(false, "wh2", &JsValue::Number(5.0)), AssetPath::Failure(m) if m == REQUIRES_WINDOWS));
        assert!(matches!(normalize_asset_path(true, "wh2", &JsValue::Number(5.0)), AssetPath::Failure(m) if m == WH3_ONLY));
        assert!(matches!(normalize_asset_path(true, "wh3", &JsValue::Number(5.0)), AssetPath::Throws(m) if m == TRIM_NOT_A_FUNCTION));
        assert!(matches!(normalize_asset_path(true, "wh3", &JsValue::Undefined), AssetPath::Failure(m) if m == NO_ASSET_PATH));
        assert!(matches!(normalize_asset_path(true, "wh3", &js(r#""  ""#)), AssetPath::Failure(m) if m == NO_ASSET_PATH));
        assert!(matches!(normalize_asset_path(true, "wh3", &text), AssetPath::Ok(p) if p == "a.vmd"));
    }

    #[test]
    fn enabled_mods_drop_bad_entries_and_keep_duplicates() {
        let mods = sanitize_enabled_mods(&js(
            r#"[{"name":"a","path":"p","loadOrder":2},{"name":"b","path":"q"},{"name":"bad","path":5},
                {"name":"neg","path":"p","loadOrder":-1},{"name":"frac","path":"p","loadOrder":1.5},
                {"name":"str","path":"p","loadOrder":"1"},"text",null,{"name":"a","path":"p","loadOrder":2},
                {"name":"n","path":"p","loadOrder":null}]"#,
        ));
        let names: Vec<_> = mods.iter().map(|m| (m.name.as_str(), m.load_order)).collect();
        assert_eq!(names, [("a", Some(2.0)), ("b", None), ("a", Some(2.0)), ("n", None)]);
        assert!(sanitize_enabled_mods(&JsValue::Null).is_empty());
    }

    #[test]
    fn animation_selections_dedupe_with_map_semantics() {
        let selections = sanitize_animation_selections(&js(
            r#"[" animations\\A.anim ", "animations\\a.anim", "", 5,
                {"path":"animations\\b.anim","packIndex":1,"fragmentPath":" f ","metadataPath":""},
                {"path":"ANIMATIONS\\B.ANIM","packIndex":1,"fragmentPath":"F"},
                {"path":"animations\\c.anim","packIndex":-1},
                {"path":"animations\\d.anim","packIndex":null},
                {"path":"animations\\e.anim","packIndex":"1"},
                {"path":"animations\\f.anim","packIndex":1.5},
                {"path":"x","packIndex":{"$number":"-0"}}]"#,
        ));
        let rendered: Vec<_> = selections.iter().map(|s| s.json.to_string()).collect();
        assert_eq!(
            rendered,
            [
                r#"{"path":"animations\\a.anim"}"#,
                r#"{"fragmentPath":"F","metadataPath":null,"packIndex":1,"path":"ANIMATIONS\\B.ANIM"}"#,
                r#"{"fragmentPath":null,"metadataPath":null,"path":"animations\\d.anim"}"#,
                r#"{"fragmentPath":null,"metadataPath":null,"packIndex":0,"path":"x"}"#,
            ]
        );
        let paths: Vec<_> = selections.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["animations\\a.anim", "ANIMATIONS\\B.ANIM", "animations\\d.anim", "x"]);
    }

    #[test]
    fn a_later_duplicate_keeps_the_first_position() {
        let selections = sanitize_animation_selections(&js(r#"["A","b","a"]"#));
        let paths: Vec<_> = selections.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(paths, ["a", "b"]);
        let variants = sanitize_variant_selections(&js(
            r#"[{"slotPath":" s1 ","choiceIndex":2},{"slotPath":"S1","choiceIndex":0},{"slotPath":"s1","choiceIndex":3},
                {"slotPath":"s2","choiceIndex":-1},{"slotPath":"","choiceIndex":1},{"slotPath":"s3","choiceIndex":1.5},null]"#,
        ));
        let pairs: Vec<_> = variants.iter().map(|v| (v.slot_path.as_str(), v.choice_index)).collect();
        assert_eq!(pairs, [("s1", 3.0), ("S1", 0.0)]);
        assert!(sanitize_variant_selections(&js("{}")).is_empty());
    }

    #[test]
    fn a_string_key_can_collide_with_a_composite_key_only_through_nul() {
        // The string entry key is the bare lower-cased path; an object entry key joins four parts with NUL.
        let selections = sanitize_animation_selections(&js(r#"["a", {"path":"a"}, "a"]"#));
        assert_eq!(selections.len(), 2);
        assert_eq!(selections[0].json.to_string(), r#"{"path":"a"}"#);
    }

    #[test]
    fn the_batch_is_capped_before_non_objects_are_dropped() {
        let mut items = vec![JsValue::Null; 150];
        items[0] = js(r#"{"variantSelections":[{"slotPath":"s","choiceIndex":1},{"slotPath":"","choiceIndex":1}]}"#);
        items[1] = JsValue::Number(5.0);
        items[2] = js("{}");
        items[3] = js("[]");
        items[99] = js("{}");
        items[100] = js("{}");
        let batch = sanitize_variant_selection_batch(&JsValue::Array(items));
        assert_eq!(batch.len(), 4);
        assert_eq!(batch[0].len(), 1);
        assert!(batch[1].is_empty() && batch[2].is_empty() && batch[3].is_empty());
        assert!(sanitize_variant_selection_batch(&JsValue::Null).is_empty());
        let full = sanitize_variant_selection_batch(&JsValue::Array(vec![js("{}"); 150]));
        assert_eq!(full.len(), MAX_BATCH_ITEMS);
    }
}
