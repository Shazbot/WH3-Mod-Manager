//! Unit Painter project and export operations (S16-1c): project v3 payloads, faction rows, pack writing and opening.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use specta_typescript::Unknown;
use tokio::sync::oneshot;
use whmm_core::db::{CellValue, DbHeader, FieldType};
use whmm_core::pack::{PackGame, PackReader};
use whmm_core::pack_write::{
    compare_packed_file_names, write_pack_sorted, PackType, PackWriteEntry,
};
use whmm_native_patches::helper::host::random_uuid;

use super::commands::AssetHostManagerResult;
use super::events::AssetHostPainterSavePathRequest;
use super::exports::AssetHostSnapshot;
use super::js::{number_to_js_string, JsValue};
use whmm_core::js::{js_trim, string_to_number};
use super::sanitize::{
    normalize_asset_path, sanitize_painter_variant_selections, AssetPath, VariantSelection,
};
use super::{AssetHostManager, HostClient, Inner};
use crate::error::CommandError;

const MAX_TEXTURES: usize = 64;
const MAX_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: usize = 256 * 1024 * 1024;
const PROJECT_TILE_SIZE: usize = 64;
const PROJECT_TILE_BYTES: usize = PROJECT_TILE_SIZE * PROJECT_TILE_SIZE * 4;
const MASK_TILE_BYTES: usize = PROJECT_TILE_SIZE * PROJECT_TILE_SIZE / 8;
const PROJECT_MANIFEST: &str = "whmm_unit_painter\\project.json";
const PAINTER_FAILURE: &str = "Failed to create the painted unit mod.";

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPainterExportArgs {
    pub ordinal: u32,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub asset_path: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub variant_selections: JsValue,
    /// Optional slot path order from the TypeScript localeCompare adapter, used only in the project manifest.
    #[serde(default)]
    #[specta(optional)]
    pub variant_selection_order: Option<Vec<String>>,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub textures: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub project_state: JsValue,
    #[serde(default)]
    #[specta(type = Unknown, optional)]
    pub target_pack_path: JsValue,
    pub snapshot: AssetHostSnapshot,
    /// Path to the bundled game schema, used only for faction-scope DB rows.
    #[serde(default)]
    #[specta(optional)]
    pub schema_path: Option<String>,
    /// Lower-cased vanilla pack names for the current game plus `allVanillaPackNames`.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_pack_names: Vec<String>,
    /// Current game's data directory, if known; only used to suggest a dialog path and defer add-mod policy to TS.
    #[serde(default)]
    #[specta(optional)]
    pub data_folder: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPainterOpenArgs {
    pub pack_path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostPainterSavePathRespondArgs {
    pub request_id: String,
    /// Absent or null means the dialog was canceled.
    #[serde(default)]
    pub file_path: Option<String>,
    /// A dialog failure rejects the queued export after releasing its slot.
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PainterResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub canceled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub variant_mesh_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub warnings: Option<Vec<String>>,
}

impl PainterResult {
    pub(crate) fn error(error: impl Into<String>) -> Self {
        Self {
            success: false,
            error: Some(error.into()),
            ..Default::default()
        }
    }
    fn canceled() -> Self {
        Self {
            success: false,
            canceled: Some(true),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PainterOpenResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub project: Option<OpenProject>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenProject {
    pub format_version: u32,
    pub source_variant_mesh_definition: String,
    pub variant_selections: Vec<OpenVariant>,
    pub active_layer_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_color_history: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faction_scope: Option<OpenFaction>,
    pub layers: Vec<OpenLayer>,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenVariant {
    pub slot_path: String,
    #[specta(type = u32)]
    pub choice_index: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenFaction {
    pub faction: String,
    pub unit_key: String,
    pub source_variant_name: String,
    pub unit_variant_name: String,
    pub unit_card: String,
    pub source_variant_details: OpenSourceDetails,
    pub new_variant_name: String,
    pub new_variant_filename: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenSourceDetails {
    pub tech_folder: String,
    pub variant_filename: String,
    pub low_poly_filename: String,
    pub mount_scale: String,
    pub scale: String,
    pub scale_variation: String,
    pub super_low_poly_filename: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenLayer {
    pub id: String,
    pub name: String,
    pub visible: bool,
    pub opacity: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub textures: Vec<OpenTexture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decal: Option<OpenDecal>,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenTexture {
    pub source_virtual_path: String,
    #[specta(type = u32)]
    pub width: usize,
    #[specta(type = u32)]
    pub height: usize,
    pub tiles: Vec<OpenTile>,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenTile {
    #[specta(type = u32)]
    pub key: usize,
    pub rgba_bytes: BufferRef,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BufferRef {
    #[serde(rename = "$buffer")]
    #[specta(type = u32)]
    pub buffer: usize,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenMask {
    #[specta(type = u32)]
    pub width: usize,
    #[specta(type = u32)]
    pub height: usize,
    pub tiles: Vec<OpenMaskTile>,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenMaskTile {
    #[specta(type = u32)]
    pub key: usize,
    pub mask_bytes: BufferRef,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenTint {
    #[specta(type = i32)]
    pub r: i64,
    #[specta(type = i32)]
    pub g: i64,
    #[specta(type = i32)]
    pub b: i64,
}
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenDecal {
    pub target_source_virtual_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal_source_virtual_path: Option<String>,
    pub source_name: String,
    #[specta(type = u32)]
    pub source_width: usize,
    #[specta(type = u32)]
    pub source_height: usize,
    pub source_rgba_bytes: BufferRef,
    pub center_u: f64,
    pub center_v: f64,
    pub width_u: f64,
    pub height_v: f64,
    pub rotation_deg: f64,
    pub tint_enabled: bool,
    pub tint: OpenTint,
    pub affect_normal: bool,
    pub normal_strength: f64,
    pub normal_height_source: String,
    pub normal_bevel_px: f64,
    pub normal_softness_px: f64,
    pub flip_x: bool,
    pub flip_y: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub placement_mask: Option<OpenMask>,
}

#[derive(Clone)]
struct ExportTexture {
    file_name: String,
    source_path: String,
    width: usize,
    height: usize,
    bytes: Vec<u8>,
}

#[derive(Clone)]
struct ProjectState {
    active_layer_id: String,
    used_color_history: Option<Vec<String>>,
    selected_color: Option<String>,
    faction_scope: Option<FactionScope>,
    layers: Vec<ProjectLayer>,
}

#[derive(Clone)]
struct ProjectLayer {
    id: String,
    name: String,
    visible: bool,
    opacity: f64,
    kind: Option<String>,
    textures: Vec<ProjectTexture>,
    decal: Option<ProjectDecal>,
}

#[derive(Clone)]
struct ProjectTexture {
    source_path: String,
    width: usize,
    height: usize,
    tiles: Vec<(usize, Vec<u8>)>,
}

#[derive(Clone)]
struct ProjectMask {
    width: usize,
    height: usize,
    tiles: Vec<(usize, Vec<u8>)>,
}

#[derive(Clone)]
struct ProjectDecal {
    target_source_path: String,
    normal_source_path: Option<String>,
    source_name: String,
    source_width: usize,
    source_height: usize,
    source_bytes: Vec<u8>,
    center_u: f64,
    center_v: f64,
    width_u: f64,
    height_v: f64,
    rotation_deg: f64,
    tint_enabled: bool,
    tint: [i64; 3],
    affect_normal: bool,
    normal_strength: f64,
    normal_height_source: String,
    normal_bevel_px: f64,
    normal_softness_px: f64,
    flip_x: bool,
    flip_y: bool,
    placement_mask: Option<ProjectMask>,
}

#[derive(Clone)]
struct FactionScope {
    faction: String,
    unit_key: String,
    source_variant_name: String,
    unit_variant_name: String,
    unit_card: String,
    tech_folder: String,
    variant_filename: String,
    low_poly_filename: String,
    mount_scale: String,
    scale: String,
    scale_variation: String,
    super_low_poly_filename: String,
    new_variant_name: String,
    new_variant_filename: String,
}

fn prop<'a>(value: &'a JsValue, name: &str) -> Option<&'a JsValue> {
    value.prop(name)
}
fn string(value: Option<&JsValue>) -> Option<&str> {
    value.and_then(JsValue::as_str)
}
fn number(value: Option<&JsValue>) -> Option<f64> {
    match value {
        Some(JsValue::Number(n)) => Some(*n),
        _ => None,
    }
}
fn array(value: Option<&JsValue>) -> Option<&[JsValue]> {
    match value {
        Some(JsValue::Array(a)) => Some(a),
        _ => None,
    }
}
fn bool(value: Option<&JsValue>) -> Option<bool> {
    match value {
        Some(JsValue::Bool(b)) => Some(*b),
        _ => None,
    }
}

fn buffer_value(value: Option<&JsValue>, buffers: &[Vec<u8>]) -> Option<Vec<u8>> {
    let JsValue::Buffer(index) = value? else {
        return None;
    };
    buffers.get(*index).cloned()
}

fn valid_integer(value: Option<&JsValue>, min: usize, max: usize) -> Option<usize> {
    let n = number(value)?;
    if !n.is_finite() || n.fract() != 0.0 || n < min as f64 || n > max as f64 {
        return None;
    }
    Some(n as usize)
}

fn trim_text(value: Option<&JsValue>, allow_empty: bool) -> Option<String> {
    let text = string(value)?.trim().to_string();
    if (!allow_empty && text.is_empty()) || text.contains('\0') || text.contains(['\r', '\n', '\t'])
    {
        return None;
    }
    Some(text)
}

fn normalize_pack_path(value: &str) -> String {
    value.replace('/', "\\").trim().to_string()
}
fn safe_pack_path(value: &str) -> bool {
    if value.is_empty()
        || value.contains('\0')
        || value.starts_with('\\')
        || value.as_bytes().get(1) == Some(&b':')
    {
        return false;
    }
    !value
        .split('\\')
        .any(|part| part.is_empty() || part == "." || part == "..")
}
fn normalize_asset_virtual_path(value: &str) -> String {
    normalize_pack_path(value)
        .trim_start_matches('\\')
        .to_lowercase()
}

fn sanitize_source_path(value: Option<&JsValue>) -> Option<String> {
    let normalized = string(value)?
        .replace('/', "\\")
        .trim()
        .trim_start_matches('\\')
        .to_string();
    if normalized.is_empty()
        || normalized.contains('\0')
        || normalized.split('\\').any(|p| p == "..")
        || !normalized.to_lowercase().ends_with(".dds")
    {
        return None;
    }
    Some(normalized)
}

fn sanitize_file_name(value: Option<&JsValue>, index: usize) -> String {
    let Some(value) = string(value) else {
        return format!("painted_texture_{:02}.rgba", index + 1);
    };
    let base = value.trim().rsplit(['\\', '/']).next().unwrap_or_default();
    let mut cleaned = String::new();
    let mut invalid = false;
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            if invalid && !cleaned.is_empty() {
                cleaned.push('_');
            }
            invalid = false;
            cleaned.push(ch);
        } else {
            invalid = true;
        }
    }
    if invalid && !cleaned.is_empty() {
        cleaned.push('_');
    }
    if cleaned.to_lowercase().ends_with(".rgba") {
        cleaned.truncate(cleaned.len() - 5);
    }
    let stem = cleaned.trim_matches(['_', '.']);
    if stem.is_empty() {
        format!("painted_texture_{:02}.rgba", index + 1)
    } else {
        format!("{stem}.rgba")
    }
}

fn sanitize_color(value: Option<&JsValue>) -> Option<String> {
    let text = string(value)?.trim().to_ascii_lowercase();
    if text.len() == 7
        && text.starts_with('#')
        && text.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    {
        Some(text)
    } else {
        None
    }
}

fn sanitize_faction_scope(value: Option<&JsValue>) -> Option<FactionScope> {
    let Some(value) = value else { return None };
    if matches!(value, JsValue::Null | JsValue::Undefined) {
        return None;
    }
    let details = prop(value, "sourceVariantDetails")?;
    let text = |obj: &JsValue, key: &str, allow_empty: bool| trim_text(prop(obj, key), allow_empty);
    let scope = FactionScope {
        faction: text(value, "faction", false)?,
        unit_key: text(value, "unitKey", false)?,
        source_variant_name: text(value, "sourceVariantName", false)?,
        unit_variant_name: text(value, "unitVariantName", true)?,
        unit_card: text(value, "unitCard", true)?,
        tech_folder: text(details, "techFolder", true)?,
        variant_filename: text(details, "variantFilename", false)?,
        low_poly_filename: text(details, "lowPolyFilename", true)?,
        mount_scale: text(details, "mountScale", true)?,
        scale: text(details, "scale", true)?,
        scale_variation: text(details, "scaleVariation", true)?,
        super_low_poly_filename: text(details, "superLowPolyFilename", true)?,
        new_variant_name: text(value, "newVariantName", false)?,
        new_variant_filename: text(value, "newVariantFilename", false)?,
    };
    if !regex_match(&scope.new_variant_name, r"^[a-zA-Z0-9_.-]{1,160}$")
        || !regex_match(&scope.new_variant_filename, r"^[a-zA-Z0-9_-]{1,120}$")
        || !regex_match(&scope.variant_filename, r"^[a-zA-Z0-9_.-]{1,160}$")
    {
        return None;
    }
    Some(scope)
}

fn regex_match(value: &str, pattern: &str) -> bool {
    let bytes = value.as_bytes();
    let (max, extra) = if pattern.contains("_-") {
        (120, b"_-".as_slice())
    } else {
        (160, b"_.-".as_slice())
    };
    bytes.len() >= 1
        && bytes.len() <= max
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || extra.contains(b))
}

fn validate_texture_bytes(
    value: Option<&JsValue>,
    width: usize,
    height: usize,
    buffers: &[Vec<u8>],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let expected = width.checked_mul(height)?.checked_mul(4)?;
    if expected == 0 || expected > max_bytes {
        return None;
    }
    let bytes = buffer_value(value, buffers)?;
    (bytes.len() == expected).then_some(bytes)
}

fn sanitize_export_textures(
    value: &JsValue,
    buffers: &[Vec<u8>],
) -> Result<Vec<ExportTexture>, String> {
    let JsValue::Array(items) = value else {
        return Err("The painted texture export payload is invalid.".to_string());
    };
    if items.len() > MAX_TEXTURES {
        return Err(format!(
            "A unit-painter export may contain at most {MAX_TEXTURES} textures."
        ));
    }
    let mut output = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0usize;
    for (index, item) in items.iter().enumerate() {
        if !item.is_object_like() || matches!(item, JsValue::Buffer(_)) {
            return Err("The painted texture export payload is invalid.".to_string());
        }
        let path = sanitize_source_path(prop(item, "sourceVirtualPath"));
        let width = valid_integer(prop(item, "width"), 1, 16384);
        let height = valid_integer(prop(item, "height"), 1, 16384);
        let bytes = width.zip(height).and_then(|(w, h)| {
            validate_texture_bytes(prop(item, "rgbaBytes"), w, h, buffers, MAX_TEXTURE_BYTES)
        });
        let Some((source_path, width, height, bytes)) = path
            .zip(width)
            .zip(height)
            .zip(bytes)
            .map(|(((p, w), h), b)| (p, w, h, b))
        else {
            return Err("One of the painted textures is invalid.".to_string());
        };
        let key = source_path.to_lowercase();
        if !seen.insert(key) {
            return Err(format!(
                "The source texture '{source_path}' appears more than once in this paint export."
            ));
        }
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_BYTES {
            return Err("The painted texture export is too large.".to_string());
        }
        output.push(ExportTexture {
            file_name: sanitize_file_name(prop(item, "fileName"), index),
            source_path,
            width,
            height,
            bytes,
        });
    }
    Ok(output)
}

fn parse_project_state(value: &JsValue, buffers: &[Vec<u8>]) -> Option<ProjectState> {
    if !value.is_object_like() || matches!(value, JsValue::Buffer(_)) {
        return None;
    }
    let active_layer_id = string(prop(value, "activeLayerId"))?.trim().to_string();
    let raw_layers = array(prop(value, "layers"))?;
    if active_layer_id.is_empty() || raw_layers.is_empty() || raw_layers.len() > 32 {
        return None;
    }
    let used_color_history = match prop(value, "usedColorHistory") {
        None | Some(JsValue::Null) => None,
        Some(JsValue::Array(values)) => {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for raw in values {
                let color = sanitize_color(Some(raw))?;
                if seen.insert(color.clone()) {
                    out.push(color);
                    if out.len() == 64 {
                        break;
                    }
                }
            }
            Some(out)
        }
        _ => return None,
    };
    let selected_color = match prop(value, "selectedColor") {
        None | Some(JsValue::Null) => None,
        Some(raw) => Some(sanitize_color(Some(raw))?),
    };
    let faction_scope = match prop(value, "factionScope") {
        None | Some(JsValue::Null) => None,
        Some(raw) => Some(sanitize_faction_scope(Some(raw))?),
    };
    let mut total_bytes = 0usize;
    let mut seen_ids = HashSet::new();
    let mut layers = Vec::new();
    for raw in raw_layers {
        if !raw.is_object_like() || matches!(raw, JsValue::Buffer(_)) {
            return None;
        }
        let id = string(prop(raw, "id"))?.trim().to_string();
        let name: String = string(prop(raw, "name"))?.trim().chars().take(80).collect();
        let visible = bool(prop(raw, "visible"))?;
        let opacity = number(prop(raw, "opacity"))?;
        let textures_raw = array(prop(raw, "textures"))?;
        if id.is_empty()
            || !regex_match(&id, r"^[a-zA-Z0-9_-]{1,80}$")
            || !seen_ids.insert(id.clone())
            || name.is_empty()
            || !opacity.is_finite()
            || !(0.0..=1.0).contains(&opacity)
            || textures_raw.len() > MAX_TEXTURES
        {
            return None;
        }
        let kind = match string(prop(raw, "kind")) {
            None => None,
            Some("paint") => Some("paint".into()),
            Some("decal") => Some("decal".into()),
            _ => return None,
        };
        let is_decal = kind.as_deref() == Some("decal");
        let decal = if is_decal {
            Some(parse_decal(prop(raw, "decal")?, buffers, &mut total_bytes)?)
        } else {
            if !matches!(prop(raw, "decal"), None | Some(JsValue::Null)) {
                return None;
            }
            None
        };
        if is_decal && !textures_raw.is_empty() {
            return None;
        }
        let mut seen_sources = HashSet::new();
        let mut textures = Vec::new();
        for texture in textures_raw {
            if !texture.is_object_like() || matches!(texture, JsValue::Buffer(_)) {
                return None;
            }
            let source_path = sanitize_source_path(prop(texture, "sourceVirtualPath"))?;
            if !seen_sources.insert(source_path.to_lowercase()) {
                return None;
            }
            let width = valid_integer(prop(texture, "width"), 1, 16384)?;
            let height = valid_integer(prop(texture, "height"), 1, 16384)?;
            let tiles_raw = array(prop(texture, "tiles"))?;
            let cols = width.div_ceil(PROJECT_TILE_SIZE);
            let rows = height.div_ceil(PROJECT_TILE_SIZE);
            let max_key = cols.checked_mul(rows)?;
            let mut seen_keys = HashSet::new();
            let mut tiles = Vec::new();
            for tile in tiles_raw {
                let key = valid_integer(prop(tile, "key"), 0, max_key.saturating_sub(1))?;
                if !seen_keys.insert(key) {
                    return None;
                }
                let bytes = validate_texture_bytes(
                    prop(tile, "rgbaBytes"),
                    PROJECT_TILE_SIZE,
                    PROJECT_TILE_SIZE,
                    buffers,
                    PROJECT_TILE_BYTES,
                )?;
                total_bytes = total_bytes.saturating_add(bytes.len());
                if total_bytes > MAX_TOTAL_BYTES {
                    return None;
                }
                tiles.push((key, bytes));
            }
            textures.push(ProjectTexture {
                source_path,
                width,
                height,
                tiles,
            });
        }
        layers.push(ProjectLayer {
            id,
            name,
            visible,
            opacity,
            kind,
            textures,
            decal,
        });
    }
    if !seen_ids.contains(&active_layer_id) {
        return None;
    }
    Some(ProjectState {
        active_layer_id,
        used_color_history,
        selected_color,
        faction_scope,
        layers,
    })
}

fn parse_decal(
    value: &JsValue,
    buffers: &[Vec<u8>],
    total_bytes: &mut usize,
) -> Option<ProjectDecal> {
    if !value.is_object_like() || matches!(value, JsValue::Buffer(_)) {
        return None;
    }
    let target_source_path = sanitize_source_path(prop(value, "targetSourceVirtualPath"))?;
    let normal_source_path = match prop(value, "normalSourceVirtualPath") {
        None | Some(JsValue::Null) => None,
        Some(v) => Some(sanitize_source_path(Some(v))?),
    };
    let source_name: String = string(prop(value, "sourceName"))?
        .trim()
        .chars()
        .take(160)
        .collect();
    if source_name.is_empty() {
        return None;
    }
    let source_width = valid_integer(prop(value, "sourceWidth"), 1, 8192)?;
    let source_height = valid_integer(prop(value, "sourceHeight"), 1, 8192)?;
    let source_bytes = validate_texture_bytes(
        prop(value, "sourceRgbaBytes"),
        source_width,
        source_height,
        buffers,
        MAX_TEXTURE_BYTES,
    )?;
    let finite = |k| number(prop(value, k)).filter(|n| n.is_finite());
    let center_u = finite("centerU")?;
    let center_v = finite("centerV")?;
    let width_u = finite("widthU")?;
    let height_v = finite("heightV")?;
    let rotation_deg = finite("rotationDeg")?;
    let tint_obj = prop(value, "tint")?;
    let tint = ["r", "g", "b"].map(|k| finite_prop(tint_obj, k));
    let tint = [tint[0]?, tint[1]?, tint[2]?];
    if tint.iter().any(|n| *n < 0.0 || *n > 255.0) || width_u <= 0.0 || height_v <= 0.0 {
        return None;
    }
    let tint_enabled = bool(prop(value, "tintEnabled"))?;
    let affect_normal = bool(prop(value, "affectNormal"))?;
    let normal_strength = finite("normalStrength")?;
    if !(-4.0..=4.0).contains(&normal_strength) {
        return None;
    }
    let normal_height_source = match string(prop(value, "normalHeightSource"))? {
        v @ ("alpha" | "luminance" | "emboss") => v.to_string(),
        _ => return None,
    };
    let normal_bevel_px = match prop(value, "normalBevelPx") {
        None | Some(JsValue::Null) => 6.0,
        Some(_) => finite("normalBevelPx")?,
    };
    let normal_softness_px = match prop(value, "normalSoftnessPx") {
        None | Some(JsValue::Null) => 1.0,
        Some(_) => finite("normalSoftnessPx")?,
    };
    if !(1.0..=32.0).contains(&normal_bevel_px) || !(0.0..=8.0).contains(&normal_softness_px) {
        return None;
    }
    let flip_x = match prop(value, "flipX") {
        None | Some(JsValue::Null) => false,
        Some(v) => bool(Some(v))?,
    };
    let flip_y = match prop(value, "flipY") {
        None | Some(JsValue::Null) => false,
        Some(v) => bool(Some(v))?,
    };
    let placement_mask = match prop(value, "placementMask") {
        None | Some(JsValue::Null) => None,
        Some(mask) => Some(parse_mask(mask, buffers, total_bytes)?),
    };
    *total_bytes = total_bytes.saturating_add(source_bytes.len());
    Some(ProjectDecal {
        target_source_path,
        normal_source_path,
        source_name,
        source_width,
        source_height,
        source_bytes,
        center_u,
        center_v,
        width_u,
        height_v,
        rotation_deg,
        tint_enabled,
        tint: tint.map(|v| v.round() as i64),
        affect_normal,
        normal_strength,
        normal_height_source,
        normal_bevel_px,
        normal_softness_px,
        flip_x,
        flip_y,
        placement_mask,
    })
}

fn finite_prop(value: &JsValue, key: &str) -> Option<f64> {
    number(prop(value, key)).filter(|v| v.is_finite())
}

fn parse_mask(
    value: &JsValue,
    buffers: &[Vec<u8>],
    total_bytes: &mut usize,
) -> Option<ProjectMask> {
    if !value.is_object_like() || matches!(value, JsValue::Buffer(_)) {
        return None;
    }
    let width = valid_integer(prop(value, "width"), 1, 16384)?;
    let height = valid_integer(prop(value, "height"), 1, 16384)?;
    let raw = array(prop(value, "tiles"))?;
    if raw.is_empty() {
        return None;
    }
    let max = width
        .div_ceil(PROJECT_TILE_SIZE)
        .checked_mul(height.div_ceil(PROJECT_TILE_SIZE))?;
    let mut seen = HashSet::new();
    let mut tiles = Vec::new();
    for t in raw {
        let key = valid_integer(prop(t, "key"), 0, max.saturating_sub(1))?;
        if !seen.insert(key) {
            return None;
        }
        let bytes = buffer_value(prop(t, "maskBytes"), buffers)?;
        if bytes.len() != MASK_TILE_BYTES {
            return None;
        }
        *total_bytes = total_bytes.saturating_add(bytes.len());
        tiles.push((key, bytes));
    }
    Some(ProjectMask {
        width,
        height,
        tiles,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format_version: u32,
    source_variant_mesh_definition: String,
    variant_selections: Vec<ManifestVariant>,
    active_layer_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    used_color_history: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    faction_scope: Option<ManifestFaction>,
    layers: Vec<ManifestLayer>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestVariant {
    slot_path: String,
    choice_index: usize,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFaction {
    faction: String,
    unit_key: String,
    source_variant_name: String,
    unit_variant_name: String,
    unit_card: String,
    source_variant_details: ManifestSourceDetails,
    new_variant_name: String,
    new_variant_filename: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestSourceDetails {
    tech_folder: String,
    variant_filename: String,
    low_poly_filename: String,
    mount_scale: String,
    scale: String,
    scale_variation: String,
    super_low_poly_filename: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestLayer {
    id: String,
    name: String,
    visible: bool,
    opacity: JsNumber,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    textures: Vec<ManifestTexture>,
    #[serde(skip_serializing_if = "Option::is_none")]
    decal: Option<ManifestDecal>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestTexture {
    source_virtual_path: String,
    width: usize,
    height: usize,
    tile_size: usize,
    tile_keys: Vec<usize>,
    file_path: String,
    encoding: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestMask {
    width: usize,
    height: usize,
    tile_size: usize,
    tile_keys: Vec<usize>,
    file_path: String,
    encoding: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ManifestDecal {
    target_source_virtual_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    normal_source_virtual_path: Option<String>,
    source_name: String,
    source_width: usize,
    source_height: usize,
    center_u: JsNumber,
    center_v: JsNumber,
    width_u: JsNumber,
    height_v: JsNumber,
    rotation_deg: JsNumber,
    tint_enabled: bool,
    tint: ManifestTint,
    affect_normal: bool,
    normal_strength: JsNumber,
    normal_height_source: String,
    normal_bevel_px: JsNumber,
    normal_softness_px: JsNumber,
    flip_x: bool,
    flip_y: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    placement_mask: Option<ManifestMask>,
    file_path: String,
    encoding: &'static str,
}
#[derive(Serialize)]
struct ManifestTint {
    r: i64,
    g: i64,
    b: i64,
}
#[derive(Clone, Copy)]
struct JsNumber(f64);
impl Serialize for JsNumber {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let text = number_to_js_string(self.0);
        let raw =
            serde_json::value::RawValue::from_string(text).map_err(serde::ser::Error::custom)?;
        raw.serialize(s)
    }
}

fn manifest_faction(scope: &FactionScope) -> ManifestFaction {
    ManifestFaction {
        faction: scope.faction.clone(),
        unit_key: scope.unit_key.clone(),
        source_variant_name: scope.source_variant_name.clone(),
        unit_variant_name: scope.unit_variant_name.clone(),
        unit_card: scope.unit_card.clone(),
        source_variant_details: ManifestSourceDetails {
            tech_folder: scope.tech_folder.clone(),
            variant_filename: scope.variant_filename.clone(),
            low_poly_filename: scope.low_poly_filename.clone(),
            mount_scale: scope.mount_scale.clone(),
            scale: scope.scale.clone(),
            scale_variation: scope.scale_variation.clone(),
            super_low_poly_filename: scope.super_low_poly_filename.clone(),
        },
        new_variant_name: scope.new_variant_name.clone(),
        new_variant_filename: scope.new_variant_filename.clone(),
    }
}

fn build_project_entries(
    source_vmd: &str,
    variants: &[VariantSelection],
    project: &ProjectState,
    variant_selection_order: Option<&[String]>,
) -> Result<Vec<PackWriteEntry>, String> {
    let source = normalize_pack_path(source_vmd)
        .trim_start_matches('\\')
        .to_string();
    if !safe_pack_path(&source) || !source.to_lowercase().ends_with(".variantmeshdefinition") {
        return Err(
            "The unit painter project contains an invalid source VariantMeshDefinition path."
                .into(),
        );
    }
    if project.layers.is_empty() || project.layers.len() > 32 {
        return Err("A unit painter project must contain between 1 and 32 paint layers.".into());
    }
    let mut ids = HashSet::new();
    let mut stored_layers = Vec::new();
    let mut packed = Vec::new();
    for (li, layer) in project.layers.iter().enumerate() {
        let id = layer.id.trim();
        let name = layer.name.trim();
        if id.is_empty()
            || !regex_match(id, r"^[a-zA-Z0-9_-]{1,80}$")
            || !ids.insert(id.to_string())
            || name.is_empty()
        {
            return Err(
                "The unit painter project contains an invalid or duplicate paint layer.".into(),
            );
        }
        if !layer.opacity.is_finite() || !(0.0..=1.0).contains(&layer.opacity) {
            return Err(format!("Paint layer '{name}' has an invalid opacity."));
        }
        let is_decal = layer.kind.as_deref() == Some("decal");
        if is_decal && layer.decal.is_none() {
            return Err(format!("Decal layer '{name}' is missing its source image."));
        }
        if !is_decal && layer.decal.is_some() {
            return Err(format!(
                "Paint layer '{name}' contains unexpected decal metadata."
            ));
        }
        if is_decal && !layer.textures.is_empty() {
            return Err(format!(
                "Decal layer '{name}' contains unexpected raster paint tiles."
            ));
        }
        let mut stored_textures = Vec::new();
        let mut seen_sources = HashSet::new();
        for (ti, texture) in layer.textures.iter().enumerate() {
            let source_path = normalize_pack_path(&texture.source_path)
                .trim_start_matches('\\')
                .to_string();
            if !safe_pack_path(&source_path) {
                return Err(format!(
                    "Paint layer '{name}' contains an invalid source texture."
                ));
            }
            if !seen_sources.insert(source_path.to_lowercase()) {
                return Err(format!(
                    "Paint layer '{name}' repeats source texture '{source_path}'."
                ));
            }
            let mut tiles = texture.tiles.clone();
            tiles.sort_by_key(|(key, _)| *key);
            let mut payload = Vec::with_capacity(tiles.len() * PROJECT_TILE_BYTES);
            for (_, bytes) in &tiles {
                payload.extend_from_slice(bytes);
            }
            let file_path = format!(
                "whmm_unit_painter\\layers\\{:02}_{}\\textures\\{:03}.tiles.zst",
                li + 1,
                id,
                ti + 1
            );
            let compressed =
                whmm_core::zstd_codec::compress(&payload, 1).map_err(|e| e.to_string())?;
            packed.push(PackWriteEntry::buffer(&file_path, compressed, false));
            stored_textures.push(ManifestTexture {
                source_virtual_path: source_path,
                width: texture.width,
                height: texture.height,
                tile_size: PROJECT_TILE_SIZE,
                tile_keys: tiles.iter().map(|(key, _)| *key).collect(),
                file_path,
                encoding: "zstd",
            });
        }
        let stored_decal = if let Some(decal) = &layer.decal {
            if !is_decal {
                return Err(format!(
                    "Paint layer '{name}' contains unexpected decal metadata."
                ));
            }
            let file_path = format!(
                "whmm_unit_painter\\layers\\{:02}_{}\\decal.rgba.zst",
                li + 1,
                id
            );
            let compressed = whmm_core::zstd_codec::compress(&decal.source_bytes, 1)
                .map_err(|e| e.to_string())?;
            packed.push(PackWriteEntry::buffer(&file_path, compressed, false));
            let mask = if let Some(mask) = &decal.placement_mask {
                let mut tiles = mask.tiles.clone();
                tiles.sort_by_key(|(key, _)| *key);
                let mut payload = Vec::with_capacity(tiles.len() * MASK_TILE_BYTES);
                for (_, bytes) in &tiles {
                    payload.extend_from_slice(bytes);
                }
                let mask_path = format!(
                    "whmm_unit_painter\\layers\\{:02}_{}\\decal.mask.zst",
                    li + 1,
                    id
                );
                let compressed =
                    whmm_core::zstd_codec::compress(&payload, 1).map_err(|e| e.to_string())?;
                packed.push(PackWriteEntry::buffer(&mask_path, compressed, false));
                Some(ManifestMask {
                    width: mask.width,
                    height: mask.height,
                    tile_size: PROJECT_TILE_SIZE,
                    tile_keys: tiles.iter().map(|(key, _)| *key).collect(),
                    file_path: mask_path,
                    encoding: "zstd",
                })
            } else {
                None
            };
            Some(ManifestDecal {
                target_source_virtual_path: normalize_pack_path(&decal.target_source_path)
                    .trim_start_matches('\\')
                    .into(),
                normal_source_virtual_path: decal
                    .normal_source_path
                    .as_ref()
                    .map(|p| normalize_pack_path(p).trim_start_matches('\\').into()),
                source_name: decal.source_name.trim().chars().take(160).collect(),
                source_width: decal.source_width,
                source_height: decal.source_height,
                center_u: JsNumber(decal.center_u),
                center_v: JsNumber(decal.center_v),
                width_u: JsNumber(decal.width_u),
                height_v: JsNumber(decal.height_v),
                rotation_deg: JsNumber(decal.rotation_deg),
                tint_enabled: decal.tint_enabled,
                tint: ManifestTint {
                    r: decal.tint[0],
                    g: decal.tint[1],
                    b: decal.tint[2],
                },
                affect_normal: decal.affect_normal,
                normal_strength: JsNumber(decal.normal_strength),
                normal_height_source: decal.normal_height_source.clone(),
                normal_bevel_px: JsNumber(decal.normal_bevel_px),
                normal_softness_px: JsNumber(decal.normal_softness_px),
                flip_x: decal.flip_x,
                flip_y: decal.flip_y,
                placement_mask: mask,
                file_path,
                encoding: "zstd",
            })
        } else {
            None
        };
        stored_layers.push(ManifestLayer {
            id: id.into(),
            name: name.chars().take(80).collect(),
            visible: layer.visible,
            opacity: JsNumber(layer.opacity),
            kind: if is_decal { Some("decal".into()) } else { None },
            textures: stored_textures,
            decal: stored_decal,
        });
    }
    if !ids.contains(&project.active_layer_id) {
        return Err("The unit painter project active layer does not exist.".into());
    }
    let manifest = Manifest {
        format_version: 3,
        source_variant_mesh_definition: source,
        variant_selections: order_variant_selections(variants, variant_selection_order)?
            .iter()
            .map(|v| ManifestVariant {
                slot_path: v.slot_path.clone(),
                choice_index: v.choice_index as usize,
            })
            .collect(),
        active_layer_id: project.active_layer_id.clone(),
        used_color_history: project.used_color_history.clone(),
        selected_color: project.selected_color.clone(),
        faction_scope: project.faction_scope.as_ref().map(manifest_faction),
        layers: stored_layers,
    };
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    packed.push(PackWriteEntry::buffer(
        PROJECT_MANIFEST,
        json.into_bytes(),
        false,
    ));
    Ok(packed)
}

/// The adapter derives the order from its case-sensitive selections, so it can still list a case-only duplicate that
/// the Rust sanitizer dropped. Remove those (same lowercase as a kept slot, different spelling); anything else stays
/// and is validated by [`order_variant_selections`].
fn drop_case_duplicate_order_entries(order: Vec<String>, variants: &[VariantSelection]) -> Vec<String> {
    let kept: HashSet<&str> = variants.iter().map(|v| v.slot_path.as_str()).collect();
    let lower: HashSet<String> = variants.iter().map(|v| v.slot_path.to_lowercase()).collect();
    order
        .into_iter()
        .filter(|path| kept.contains(path.as_str()) || !lower.contains(&path.to_lowercase()))
        .collect()
}

/// Apply adapter-provided `localeCompare` ranks to the manifest only. Direct Rust callers get a stable Unicode lexical
/// fallback; host export requests retain the sanitized input insertion order.
fn order_variant_selections(
    variants: &[VariantSelection],
    order: Option<&[String]>,
) -> Result<Vec<VariantSelection>, String> {
    let Some(order) = order else {
        let mut sorted = variants.to_vec();
        sorted.sort_by(|a, b| a.slot_path.cmp(&b.slot_path));
        return Ok(sorted);
    };
    if order.len() != variants.len() {
        return Err("The unit painter variant selection order is invalid.".into());
    }
    let mut by_path = HashMap::with_capacity(variants.len());
    for variant in variants {
        by_path.insert(variant.slot_path.as_str(), variant);
    }
    let mut seen = HashSet::with_capacity(order.len());
    let mut sorted = Vec::with_capacity(order.len());
    for path in order {
        if !seen.insert(path.as_str()) {
            return Err("The unit painter variant selection order is invalid.".into());
        }
        let Some(variant) = by_path.get(path.as_str()) else {
            return Err("The unit painter variant selection order is invalid.".into());
        };
        sorted.push((*variant).clone());
    }
    Ok(sorted)
}

fn generated_game_entries(
    generated_dir: &Path,
    paths: &[String],
    expected_vmd: &str,
) -> Result<(Vec<PackWriteEntry>, String), String> {
    let expected = normalize_asset_virtual_path(expected_vmd);
    let mut found = false;
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for raw in paths {
        let normalized = normalize_pack_path(raw);
        if !safe_pack_path(&normalized) {
            return Err(format!(
                "WH3AssetHost returned an unsafe generated file path: {raw}"
            ));
        }
        if !normalized.contains('\\')
            && normalized
                .to_lowercase()
                .starts_with("whmm_unit_painter_manifest_")
            && normalized.to_lowercase().ends_with(".json")
        {
            continue;
        }
        let key = normalized.to_lowercase();
        if !seen.insert(key.clone()) {
            return Err(format!(
                "WH3AssetHost returned the generated file twice: {normalized}"
            ));
        }
        let full = normalized
            .split('\\')
            .fold(generated_dir.to_path_buf(), |p, part| p.join(part));
        let bytes = std::fs::read(&full).map_err(|e| e.to_string())?;
        if key == expected {
            found = true;
        }
        files.push(PackWriteEntry::buffer(normalized, bytes, false));
    }
    if !found {
        return Err(format!(
            "Painted export did not contain the source VariantMeshDefinition override '{}'.",
            normalize_pack_path(expected_vmd)
        ));
    }
    if files.is_empty() {
        return Err("Painted export did not produce any packable game files.".into());
    }
    Ok((files, normalize_pack_path(expected_vmd)))
}

fn basename_any(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}
fn ensure_pack_extension(path: &str) -> String {
    if path.to_lowercase().ends_with(".pack") {
        path.to_string()
    } else {
        format!("{path}.pack")
    }
}
fn default_pack_name(asset: &str) -> String {
    let normalized = normalize_pack_path(asset);
    let file = basename_any(&normalized);
    let mut stem = file.to_string();
    if stem.to_lowercase().ends_with(".variantmeshdefinition") {
        stem.truncate(stem.len() - ".variantmeshdefinition".len());
    }
    if let Some(i) = stem.rfind('.') {
        stem.truncate(i);
    }
    let safe = collapse_invalid(&stem, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
    })
    .trim_matches('_')
    .chars()
    .take(80)
    .collect::<String>();
    format!(
        "{}_painted.pack",
        if safe.is_empty() { "unit" } else { &safe }
    )
}
fn namespace_name(pack_path: &str, asset: &str) -> String {
    let normalized = normalize_pack_path(pack_path);
    let name = basename_any(&normalized);
    let stem = name.strip_suffix_ignore_ascii_case(".pack").unwrap_or(name);
    let source = default_pack_name(asset);
    let source_stem = source
        .strip_suffix_ignore_ascii_case(".pack")
        .unwrap_or(&source);
    let candidate = if stem.is_empty() { source_stem } else { stem };
    let lowered = candidate.to_lowercase();
    let sanitized = collapse_invalid(&lowered, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
    })
    .trim_matches('_')
    .chars()
    .take(64)
    .collect::<String>();
    if sanitized.is_empty() {
        "painted_unit".into()
    } else {
        sanitized
    }
}
trait StripSuffixAscii {
    fn strip_suffix_ignore_ascii_case<'a>(&'a self, suffix: &str) -> Option<&'a str>;
}
impl StripSuffixAscii for str {
    fn strip_suffix_ignore_ascii_case<'a>(&'a self, suffix: &str) -> Option<&'a str> {
        let split = self.len().checked_sub(suffix.len())?;
        let prefix = self.get(..split)?;
        let tail = self.get(split..)?;
        if tail.eq_ignore_ascii_case(suffix) {
            Some(prefix)
        } else {
            None
        }
    }
}

fn collapse_invalid(value: &str, allowed: impl Fn(char) -> bool) -> String {
    let mut out = String::new();
    let mut in_invalid = false;
    for ch in value.chars() {
        if allowed(ch) {
            in_invalid = false;
            out.push(ch);
        } else if !in_invalid {
            in_invalid = true;
            out.push('_');
        }
    }
    out
}

fn absolute_path(path: &str, windows: bool) -> Result<String, String> {
    let cwd = std::env::current_dir()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    Ok(if windows {
        super::win32::resolve(&[path], &cwd)
    } else {
        crate::file_identity::node_resolve(path)
    })
}

fn schema_row(
    root: &Value,
    table: &str,
    values: &HashMap<&str, String>,
) -> Result<(whmm_core::db::DbVersion, Vec<CellValue>), String> {
    let version = root
        .get("definitions")
        .and_then(|v| v.get(table))
        .and_then(Value::as_array)
        .and_then(|v| v.first())
        .ok_or_else(|| format!("No bundled schema exists for table {table}"))?;
    let schema: whmm_core::db::DbVersion =
        serde_json::from_value(version.clone()).map_err(|e| e.to_string())?;
    let fields = version
        .get("fields")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("No bundled schema exists for table {table}"))?;
    if fields.is_empty() {
        return Err("Cannot serialize rows with an empty schema".into());
    }
    let mut row = Vec::with_capacity(fields.len());
    for field in fields {
        let name = field
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let kind = FieldType::from_name(
            field
                .get("field_type")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let default = field
            .get("default_value")
            .and_then(Value::as_str)
            .unwrap_or("");
        let supplied = values.get(name);
        let cell = match kind {
            FieldType::StringU8 => {
                CellValue::StringU8(supplied.map(String::as_str).unwrap_or(default).to_string())
            }
            FieldType::OptionalStringU8 => {
                let text = supplied.map(String::as_str).unwrap_or(default);
                let text = if supplied.is_none() && text == "0" {
                    ""
                } else {
                    text
                };
                CellValue::OptionalStringU8((!text.is_empty()).then(|| text.to_string()))
            }
            FieldType::StringU16 => CellValue::StringU16(
                supplied
                    .map(String::as_str)
                    .unwrap_or(default)
                    .encode_utf16()
                    .collect(),
            ),
            FieldType::Boolean => {
                let text = supplied
                    .map(String::as_str)
                    .unwrap_or(default);
                let text = js_trim(text).to_ascii_lowercase();
                CellValue::Boolean(u8::from(matches!(text.as_str(), "1" | "true" | "yes")))
            }
            FieldType::F32 => {
                let text = supplied.map(String::as_str).unwrap_or(default);
                let parsed = (!js_trim(text).is_empty())
                    .then(|| string_to_number(text))
                    .filter(|n| n.is_finite());
                let n = parsed
                    .or_else(|| Some(string_to_number(default)))
                    .filter(|n| n.is_finite())
                    .unwrap_or(0.0);
                CellValue::F32(n as f32)
            }
            FieldType::F64 => {
                let text = supplied.map(String::as_str).unwrap_or(default);
                let parsed = (!js_trim(text).is_empty())
                    .then(|| string_to_number(text))
                    .filter(|n| n.is_finite());
                let n = parsed
                    .or_else(|| Some(string_to_number(default)))
                    .filter(|n| n.is_finite())
                    .unwrap_or(0.0);
                CellValue::F64(n)
            }
            FieldType::I16 | FieldType::I32 | FieldType::I64 | FieldType::ColourRGB => {
                let text = js_trim(supplied.map(String::as_str).unwrap_or(default));
                let valid = !text.is_empty()
                    && (text
                        .bytes()
                        .enumerate()
                        .all(|(i, b)| b.is_ascii_digit() || (i == 0 && b == b'-')));
                let n = if valid {
                    text.parse::<i64>().unwrap_or(0)
                } else {
                    string_to_number(default) as i64
                };
                match kind {
                    FieldType::I16 => CellValue::I16(n as i16),
                    FieldType::I32 | FieldType::ColourRGB => CellValue::I32(n as i32),
                    _ => CellValue::I64(n),
                }
            }
            FieldType::Unknown(name) => return Err(format!("Unsupported DB field type {name}")),
        };
        row.push(cell);
    }
    Ok((schema, row))
}

fn faction_entries(scope: &FactionScope, schema_path: &str) -> Result<Vec<PackWriteEntry>, String> {
    let compressed =
        std::fs::read(schema_path).map_err(|e| format!("Cannot read schema {schema_path}: {e}"))?;
    let bytes = whmm_core::zstd_codec::decompress(&compressed)
        .map_err(|e| format!("Failed to decompress schema {schema_path}: {e}"))?;
    let root: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid schema JSON: {e}"))?;
    let has_table = |name: &str| {
        root.get("definitions")
            .and_then(|v| v.get(name))
            .and_then(Value::as_array)
            .is_some_and(|versions| !versions.is_empty())
    };
    if !has_table("variants_tables") || !has_table("unit_variants_tables") {
        return Err("The WH3 DB schema is missing variants_tables or unit_variants_tables.".into());
    }
    let mut variants = HashMap::new();
    variants.insert("variant_name", scope.new_variant_name.clone());
    variants.insert("tech_folder", scope.tech_folder.clone());
    variants.insert("variant_filename", scope.new_variant_filename.clone());
    variants.insert("low_poly_filename", scope.low_poly_filename.clone());
    variants.insert("mount_scale", scope.mount_scale.clone());
    variants.insert("scale", scope.scale.clone());
    variants.insert("scale_variation", scope.scale_variation.clone());
    variants.insert(
        "super_low_poly_filename",
        scope.super_low_poly_filename.clone(),
    );
    let (schema, row) = schema_row(&root, "variants_tables", &variants)?;
    let a = whmm_core::db::encode_db_table(
        &DbHeader {
            version: Some(schema.version),
            table_flag: 1,
            ..Default::default()
        },
        &schema,
        &[row],
    )
    .map_err(|e| e.to_string())?;
    let mut unit = HashMap::new();
    unit.insert("faction", scope.faction.clone());
    unit.insert("unit", scope.unit_key.clone());
    unit.insert("name", scope.unit_variant_name.clone());
    unit.insert("variant", scope.new_variant_name.clone());
    unit.insert("unit_card", scope.unit_card.clone());
    let (schema, row) = schema_row(&root, "unit_variants_tables", &unit)?;
    let b = whmm_core::db::encode_db_table(
        &DbHeader {
            version: Some(schema.version),
            table_flag: 1,
            ..Default::default()
        },
        &schema,
        &[row],
    )
    .map_err(|e| e.to_string())?;
    Ok(vec![
        PackWriteEntry::buffer(
            format!(
                "db\\variants_tables\\whmm_unit_painter_{}",
                scope.new_variant_filename
            ),
            a,
            false,
        ),
        PackWriteEntry::buffer(
            format!(
                "db\\unit_variants_tables\\whmm_unit_painter_{}",
                scope.new_variant_filename
            ),
            b,
            false,
        ),
    ])
}

impl Inner {
    async fn request_painter_save_path(
        &self,
        default_path: String,
    ) -> Result<Option<String>, String> {
        let request_id = random_uuid();
        let (tx, rx) = oneshot::channel();
        self.painter_saves
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(request_id.clone(), tx);
        self.emit(&AssetHostPainterSavePathRequest {
            request_id: request_id.clone(),
            default_path,
        });
        let result = rx.await.unwrap_or(Ok(None));
        self.painter_saves
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&request_id);
        result
    }
}

impl AssetHostManager {
    pub(crate) fn respond_painter_save_path(
        &self,
        args: AssetHostPainterSavePathRespondArgs,
    ) -> AssetHostManagerResult {
        let tx = self
            .inner
            .painter_saves
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&args.request_id);
        match tx {
            Some(tx) => {
                let result = match args.error.filter(|error| !error.is_empty()) {
                    Some(error) => Err(error),
                    None => Ok(args.file_path.filter(|p| !p.is_empty())),
                };
                let _ = tx.send(result);
                AssetHostManagerResult::ok()
            }
            None => AssetHostManagerResult::failed(
                "The painter save path request is no longer pending.",
            ),
        }
    }

    pub(crate) async fn export_painter(
        &self,
        args: AssetHostPainterExportArgs,
        buffers: Vec<Vec<u8>>,
    ) -> Result<PainterResult, CommandError> {
        let _collect = crate::backend::CollectAfter;
        let inner = &self.inner;
        let (_slot, _queued_at, generation) = inner.enter_queue(args.ordinal).await.turn().await;
        let asset_value = match &args.asset_path {
            JsValue::String(s) => s.trim().to_string(),
            _ => String::new(),
        };
        let asset = match normalize_asset_path(
            self.inner.config.windows,
            &args.snapshot.game,
            &JsValue::String(asset_value),
        ) {
            AssetPath::Ok(v) => v,
            AssetPath::Failure(e) => return Ok(PainterResult::error(e)),
            AssetPath::Throws(e) => return Err(CommandError::new("TypeError", e)),
        };
        let Some(project) = parse_project_state(&args.project_state, &buffers) else {
            return Ok(PainterResult::error(
                "The unit painter layer project payload is invalid.",
            ));
        };
        let textures = match sanitize_export_textures(&args.textures, &buffers) {
            Ok(v) => v,
            Err(e) => return Ok(PainterResult::error(e)),
        };
        let requested = string(Some(&args.target_pack_path))
            .unwrap_or_default()
            .trim();
        let pack_path = if requested.is_empty() {
            let name = default_pack_name(&asset);
            let default_path = match args.data_folder.as_deref().filter(|s| !s.is_empty()) {
                Some(folder) => Path::new(folder).join(&name).to_string_lossy().to_string(),
                None => name,
            };
            let Some(chosen) = inner
                .request_painter_save_path(default_path)
                .await
                .map_err(|error| CommandError::new("DialogError", error))?
            else {
                return Ok(PainterResult::canceled());
            };
            ensure_pack_extension(&chosen)
        } else {
            // `windows` controls the emulated asset-path validation in cross-platform tests; file-system resolution
            // always follows the host process so POSIX temp paths stay absolute on Linux.
            ensure_pack_extension(
                &absolute_path(requested, cfg!(windows)).map_err(CommandError::invalid_args)?,
            )
        };
        let pack_name = basename_any(&pack_path).to_lowercase();
        if args
            .vanilla_pack_names
            .iter()
            .any(|name| name.to_lowercase() == pack_name)
        {
            return Ok(PainterResult::error(format!(
                "'{}' is a vanilla game pack and cannot be overwritten by the unit painter.",
                basename_any(&pack_path)
            )));
        }
        let variants = sanitize_painter_variant_selections(&args.variant_selections);
        let variant_selection_order = args
            .variant_selection_order
            .map(|order| drop_case_duplicate_order_entries(order, &variants));
        if textures.is_empty() {
            let entries = match tokio::task::spawn_blocking(move || {
                build_project_entries(
                    &asset,
                    &variants,
                    &project,
                    variant_selection_order.as_deref(),
                )
            })
            .await
            {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => return Ok(PainterResult::error(e)),
                Err(e) => return Ok(PainterResult::error(e.to_string())),
            };
            match write_pack(inner.clone(), None, &pack_path, entries).await {
                Ok(files) => {
                    return Ok(PainterResult {
                        success: true,
                        pack_path: Some(pack_path),
                        files: Some(files),
                        warnings: Some(Vec::new()),
                        ..Default::default()
                    });
                }
                Err(e) => return Ok(PainterResult::error(e)),
            }
        }

        let namespace = namespace_name(&pack_path, &asset);
        let stage_id = format!("unit-painter-{}", random_uuid());
        let stage_root = Path::new(&args.snapshot.output_root).join(&stage_id);
        let input_dir = stage_root.join("input");
        let generated_dir = stage_root.join("generated");
        let mut host: Option<Arc<HostClient>> = None;
        let mut dispose_on_error = true;
        let outcome:Result<PainterResult,String>=async{
            let prepared=inner.prepare_host(&args.snapshot,generation).await?;host=Some(prepared.clone());inner.assert_active_now(generation)?;
            let input_for_create=input_dir.clone();let generated_for_create=generated_dir.clone();
            tokio::task::spawn_blocking(move||{std::fs::create_dir_all(input_for_create).map_err(|e|e.to_string())?;std::fs::create_dir_all(generated_for_create).map_err(|e|e.to_string())}).await.map_err(|e|e.to_string())??;
            let mut staged=Vec::new();for (index,texture) in textures.into_iter().enumerate(){
                let staged_name=format!("{:02}_{}",index+1,texture.file_name);let path=input_dir.join(&staged_name);let bytes=texture.bytes;
                tokio::task::spawn_blocking(move||std::fs::write(path,bytes).map_err(|e|e.to_string())).await.map_err(|e|e.to_string())??;
                staged.push(json!({"sourceVirtualPath":texture.source_path,"rgbaPath":format!("{}\\input\\{}",stage_id,staged_name),"width":texture.width,"height":texture.height}));
            }
            let fields=json!({"assetPath":asset,"outputDirectory":format!("{}\\generated",stage_id),"variantName":namespace,"textures":staged,"variantSelections":variants.iter().map(VariantSelection::to_json).collect::<Vec<_>>()});
            let result=inner.host_call_timeout(&prepared,"exportPaintedVariant",fields,inner.config.painter_request_timeout).await?;inner.assert_active_now(generation)?;
            let warnings=messages(result.get("warnings"));
            let variant_path=result.get("variantMeshVirtualPath").and_then(Value::as_str).unwrap_or_default();
            if result.get("success").and_then(Value::as_bool)!=Some(true)||variant_path.is_empty(){
                let errors=messages(result.get("errors")).into_iter().filter(|s|!s.is_empty()).collect::<Vec<_>>().join(" | ");
                return Ok(PainterResult{success:false,error:Some(if errors.is_empty(){"WH3AssetHost could not create the painted unit variant.".into()}else{errors}),warnings:Some(warnings),..Default::default()});
            }
            if normalize_asset_virtual_path(variant_path)!=normalize_asset_virtual_path(&asset){
                return Ok(PainterResult{success:false,error:Some("WH3AssetHost did not export the painted VariantMeshDefinition at the source path. Rebuild the bundled asset host before creating a painted mod.".into()),warnings:Some(warnings),..Default::default()});
            }
            let paths=match result.get("files") {None|Some(Value::Null)=>Vec::new(),Some(Value::Array(values))=>values.iter().map(|value|value.as_str().map(str::to_string).ok_or_else(||"WH3AssetHost returned an invalid generated file path.".to_string())).collect::<Result<Vec<_>,_>>()?,_=>return Err("WH3AssetHost returned an invalid generated file path.".into())};
            let scope=project.faction_scope.clone();
            let asset_for_build=asset;let project_for_build=project;let variants_for_build=variants;
            let generated_for_build=generated_dir.clone();let paths_for_build=paths;let game=args.snapshot.game.clone();
            let schema_path=args.schema_path.clone();let default_variant_path=variant_path.to_string();
            let (game_files,variant_mesh_path)=tokio::task::spawn_blocking(move||{
                let (mut game_files,_) = generated_game_entries(&generated_for_build,&paths_for_build,&asset_for_build)?;
                let mut variant_mesh_path=default_variant_path;
                if let Some(scope)=&scope {
                    let root=normalize_asset_virtual_path(&asset_for_build);
                    let root_file=game_files.iter_mut().find(|file|normalize_asset_virtual_path(&file.name)==root).ok_or_else(||"The painted export did not contain its root VariantMeshDefinition.".to_string())?;
                    variant_mesh_path=format!("variantmeshes\\variantmeshdefinitions\\{}.variantmeshdefinition",scope.new_variant_filename);root_file.name=variant_mesh_path.clone();
                    if game!="wh3"{return Err("Faction-scoped unit painter variants are currently supported for WH3 only.".into());}
                    let schema_path=schema_path.as_deref().ok_or_else(||"The WH3 DB schema is missing variants_tables or unit_variants_tables.".to_string())?;
                    game_files.extend(faction_entries(scope,schema_path)?);
                }
                game_files.extend(build_project_entries(&asset_for_build,&variants_for_build,&project_for_build,variant_selection_order.as_deref())?);
                Ok::<_,String>((game_files,variant_mesh_path))
            }).await.map_err(|e|e.to_string())??;
            #[cfg(test)]
            if let Some((entered,release))=&inner.config.painter_build_hold {
                entered.notify_one();
                release.notified().await;
            }
            // Rust-only S16 decision 8: do not publish a painter pack after the host generation becomes stale.
            if let Err(error)=inner.assert_active_now(generation){dispose_on_error=false;return Err(error);}
            let files=write_pack(inner.clone(),Some(generation),&pack_path,game_files).await?;
            Ok(PainterResult{success:true,pack_path:Some(pack_path.clone()),files:Some(files),variant_mesh_path:Some(variant_mesh_path),warnings:Some(warnings),..Default::default()})
        }.await;
        let result = match outcome {
            Ok(v) => v,
            Err(error) => {
                if dispose_on_error {
                    if let Some(host) = &host {
                        inner.dispose_operation_host(host);
                    }
                }
                PainterResult::error(if error.is_empty() {
                    PAINTER_FAILURE.into()
                } else {
                    error
                })
            }
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _ = std::fs::remove_dir_all(stage_root);
        })
        .await;
        Ok(result)
    }
}

fn messages(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => o
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            _ => String::new(),
        })
        .collect()
}

async fn write_pack(
    inner: Arc<Inner>,
    generation: Option<u32>,
    path: &str,
    mut entries: Vec<PackWriteEntry>,
) -> Result<Vec<String>, String> {
    entries.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
    let names = entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
    #[cfg(test)]
    {
        if let Some(record) = &inner.config.painter_pack_write {
            record(path.to_string(), names.clone());
        }
    }
    #[cfg(test)]
    let injected_error = inner.config.painter_write_error.clone();
    #[cfg(not(test))]
    let injected_error: Option<String> = None;
    let path = path.to_string();
    let names_out = names.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(error) = injected_error {
            return Err(error);
        }
        if let Some(parent) = Path::new(&path).parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if let Some(generation) = generation {
            inner.assert_active_now(generation)?;
        }
        write_pack_sorted(&path, PackGame::Wh3, entries, &[], PackType::Mod)
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(names_out)
    })
    .await
    .map_err(|e| e.to_string())?
}

fn vstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}
fn vint(v: &Value, k: &str) -> Option<usize> {
    usize::try_from(v.get(k)?.as_u64()?).ok()
}
fn vnum(v: &Value, k: &str) -> Option<f64> {
    v.get(k)?.as_f64().filter(|n| n.is_finite())
}
fn vbool(v: &Value, k: &str) -> Option<bool> {
    v.get(k)?.as_bool()
}
fn valid_color(v: &str) -> bool {
    v.len() == 7 && v.starts_with('#') && v.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
}

struct ParsedProject {
    format_version: u32,
    source: String,
    variants: Vec<OpenVariant>,
    active: String,
    colors: Option<Vec<String>>,
    selected: Option<String>,
    faction: Option<OpenFaction>,
    layers: Vec<ParsedLayer>,
}
struct ParsedLayer {
    id: String,
    name: String,
    visible: bool,
    opacity: f64,
    kind: Option<String>,
    textures: Vec<ParsedTexture>,
    decal: Option<ParsedDecal>,
}
struct ParsedTexture {
    source: String,
    width: usize,
    height: usize,
    keys: Vec<usize>,
    file: String,
}
struct ParsedMask {
    width: usize,
    height: usize,
    keys: Vec<usize>,
    file: String,
}
struct ParsedDecal {
    target: String,
    normal: Option<String>,
    source_name: String,
    source_width: usize,
    source_height: usize,
    center_u: f64,
    center_v: f64,
    width_u: f64,
    height_v: f64,
    rotation: f64,
    tint_enabled: bool,
    tint: OpenTint,
    affect_normal: bool,
    normal_strength: f64,
    normal_height: String,
    bevel: f64,
    softness: f64,
    flip_x: bool,
    flip_y: bool,
    file: String,
    mask: Option<ParsedMask>,
}

fn parse_manifest(text: &str) -> Result<ParsedProject, String> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| "The unit painter project manifest is not valid JSON.".to_string())?;
    let version = value
        .get("formatVersion")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if version != 3 {
        return Err(format!(
            "Unsupported unit painter project format '{}'. Expected version 3.",
            value
                .get("formatVersion")
                .map(Value::to_string)
                .unwrap_or_else(|| "undefined".into())
        ));
    }
    let source = vstr(&value, "sourceVariantMeshDefinition")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "The unit painter project is missing its source VariantMeshDefinition.".to_string()
        })?;
    let source = normalize_pack_path(source)
        .trim_start_matches('\\')
        .to_string();
    if !safe_pack_path(&source) || !source.to_lowercase().ends_with(".variantmeshdefinition") {
        return Err(
            "The unit painter project contains an invalid source VariantMeshDefinition path."
                .into(),
        );
    }
    let raw_variants = value
        .get("variantSelections")
        .and_then(Value::as_array)
        .ok_or_else(|| "The unit painter project manifest is incomplete.".to_string())?;
    let mut variants = Vec::new();
    let mut slots = HashSet::new();
    for raw in raw_variants {
        let Some(slot) = raw
            .get("slotPath")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Err("The unit painter project contains an invalid variant selection.".into());
        };
        let Some(choice) = raw
            .get("choiceIndex")
            .and_then(Value::as_u64)
            .and_then(|v| usize::try_from(v).ok())
        else {
            return Err("The unit painter project contains an invalid variant selection.".into());
        };
        if !slots.insert(slot.to_lowercase()) {
            return Err(format!("The unit painter project repeats slot '{slot}'."));
        }
        variants.push(OpenVariant {
            slot_path: slot.to_string(),
            choice_index: choice,
        });
    }
    let raw_layers = value
        .get("layers")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            "The unit painter project contains an invalid paint layer stack.".to_string()
        })?;
    if raw_layers.is_empty() || raw_layers.len() > 32 {
        return Err("The unit painter project contains an invalid paint layer stack.".into());
    }
    let active = vstr(&value, "activeLayerId")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "The unit painter project active layer is invalid.".to_string())?
        .to_string();
    let colors = match value.get("usedColorHistory") {
        None | Some(Value::Null) => None,
        Some(Value::Array(raw)) => {
            let mut colors = Vec::new();
            let mut seen = HashSet::new();
            for item in raw {
                let Some(text) = item.as_str() else {
                    return Err(
                        "The unit painter project contains invalid used-colour history.".into(),
                    );
                };
                let color = text.trim().to_ascii_lowercase();
                if !valid_color(&color) {
                    return Err(
                        "The unit painter project contains invalid used-colour history.".into(),
                    );
                }
                if seen.insert(color.clone()) {
                    colors.push(color);
                    if colors.len() == 64 {
                        break;
                    }
                }
            }
            Some(colors)
        }
        _ => return Err("The unit painter project contains invalid used-colour history.".into()),
    };
    let selected = match value.get("selectedColor") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => {
            let c = raw.trim().to_ascii_lowercase();
            if !valid_color(&c) {
                return Err("The unit painter project contains an invalid selected color.".into());
            }
            Some(c)
        }
        _ => return Err("The unit painter project contains an invalid selected color.".into()),
    };
    let faction = match value.get("factionScope") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            serde_json::from_value::<OpenFaction>(v.clone()).map_err(|_| {
                "The unit painter project contains invalid faction-scope metadata.".to_string()
            })?,
        ),
    };
    let mut ids = HashSet::new();
    let mut layers = Vec::new();
    for raw in raw_layers {
        let Some(id) = vstr(raw, "id")
            .map(str::trim)
            .filter(|s| regex_match(s, r"^[a-zA-Z0-9_-]{1,80}$"))
        else {
            return Err("The unit painter project contains an invalid paint layer.".into());
        };
        if !ids.insert(id.to_string()) {
            return Err(
                "The unit painter project contains an invalid or duplicate paint layer.".into(),
            );
        }
        let Some(name) = vstr(raw, "name").map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("The unit painter project contains an invalid paint layer.".into());
        };
        let visible = vbool(raw, "visible").ok_or_else(|| {
            "The unit painter project contains an invalid paint layer.".to_string()
        })?;
        let opacity = vnum(raw, "opacity").ok_or_else(|| {
            "The unit painter project contains an invalid paint layer.".to_string()
        })?;
        if !(0.0..=1.0).contains(&opacity) {
            return Err(format!("Paint layer '{name}' has an invalid opacity."));
        }
        let kind = match raw.get("kind") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s == "paint" || s == "decal" => Some(s.clone()),
            _ => {
                return Err(
                    "The unit painter project contains an invalid paint layer kind.".into(),
                );
            }
        };
        let raw_textures = raw
            .get("textures")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                "The unit painter project contains an invalid paint layer.".to_string()
            })?;
        let mut textures = Vec::new();
        let mut seen_source = HashSet::new();
        for texture in raw_textures {
            let source_path = vstr(texture, "sourceVirtualPath")
                .map(|s| normalize_pack_path(s))
                .map(|s| s.trim_start_matches('\\').to_string())
                .filter(|s| safe_pack_path(s))
                .ok_or_else(|| {
                    "The unit painter project contains an invalid painted texture.".to_string()
                })?;
            if !seen_source.insert(source_path.to_lowercase()) {
                return Err(format!(
                    "Paint layer '{name}' repeats source texture '{source_path}'."
                ));
            }
            let width = vint(texture, "width")
                .filter(|n| *n > 0 && *n <= 16384)
                .ok_or_else(|| {
                    "The unit painter project contains an invalid painted texture.".to_string()
                })?;
            let height = vint(texture, "height")
                .filter(|n| *n > 0 && *n <= 16384)
                .ok_or_else(|| {
                    "The unit painter project contains an invalid painted texture.".to_string()
                })?;
            let file = vstr(texture, "filePath")
                .map(normalize_pack_path)
                .ok_or_else(|| {
                    "The unit painter project contains an invalid painted texture.".to_string()
                })?;
            if texture.get("tileSize").and_then(Value::as_u64) != Some(64)
                || vstr(texture, "encoding") != Some("zstd")
                || !file.to_lowercase().ends_with(".tiles.zst")
                || !safe_pack_path(&file)
            {
                return Err("The unit painter project contains an invalid painted texture.".into());
            }
            let keys = tile_keys(
                texture,
                "tileKeys",
                PROJECT_TILE_SIZE,
                width,
                height,
                "The unit painter project contains invalid or duplicate tile keys.",
            )?;
            textures.push(ParsedTexture {
                source: source_path,
                width,
                height,
                keys,
                file,
            });
        }
        let decal = match raw.get("decal") {
            None | Some(Value::Null) => None,
            Some(v) => Some(parse_manifest_decal(v, name)?),
        };
        if kind.as_deref() == Some("decal") && !textures.is_empty() {
            return Err(format!(
                "Decal layer '{name}' contains unexpected raster paint tiles."
            ));
        }
        if kind.as_deref() == Some("decal") && decal.is_none() {
            return Err(format!("Decal layer '{name}' is missing its decal data."));
        }
        if kind.as_deref() != Some("decal") && decal.is_some() {
            return Err(format!(
                "Paint layer '{name}' contains unexpected decal data."
            ));
        }
        layers.push(ParsedLayer {
            id: id.into(),
            name: name.into(),
            visible,
            opacity,
            kind,
            textures,
            decal,
        });
    }
    if !ids.contains(&active) {
        return Err("The unit painter project active layer is invalid.".into());
    }
    Ok(ParsedProject {
        format_version: 3,
        source,
        variants,
        active,
        colors,
        selected,
        faction,
        layers,
    })
}

fn tile_keys(
    v: &Value,
    key: &str,
    tile_size: usize,
    width: usize,
    height: usize,
    error: &str,
) -> Result<Vec<usize>, String> {
    let values = v
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| error.to_string())?;
    let max = width
        .div_ceil(tile_size)
        .checked_mul(height.div_ceil(tile_size))
        .ok_or_else(|| error.to_string())?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in values {
        let n = raw
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| error.to_string())?;
        if n >= max || !seen.insert(n) {
            return Err(error.into());
        }
        out.push(n);
    }
    if out.is_empty() {
        return Err(error.into());
    }
    Ok(out)
}

fn parse_manifest_decal(v: &Value, name: &str) -> Result<ParsedDecal, String> {
    let bad = format!("Decal layer '{name}' contains invalid decal data.");
    let path = |key: &str, allow_missing: bool| -> Result<Option<String>, String> {
        match v.get(key) {
            None | Some(Value::Null) if allow_missing => Ok(None),
            Some(Value::String(s)) => {
                let p = normalize_pack_path(s).trim_start_matches('\\').to_string();
                if safe_pack_path(&p) {
                    Ok(Some(p))
                } else {
                    Err(bad.clone())
                }
            }
            _ => Err(bad.clone()),
        }
    };
    let target = path("targetSourceVirtualPath", false)?.ok_or_else(|| bad.clone())?;
    let normal = path("normalSourceVirtualPath", true)?;
    let source_name = vstr(v, "sourceName")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad.clone())?
        .to_string();
    let source_width = vint(v, "sourceWidth")
        .filter(|n| *n > 0 && *n <= 8192)
        .ok_or_else(|| bad.clone())?;
    let source_height = vint(v, "sourceHeight")
        .filter(|n| *n > 0 && *n <= 8192)
        .ok_or_else(|| bad.clone())?;
    let mut nums = Vec::new();
    for key in [
        "centerU",
        "centerV",
        "widthU",
        "heightV",
        "rotationDeg",
        "normalStrength",
        "normalBevelPx",
        "normalSoftnessPx",
    ] {
        nums.push(vnum(v, key).ok_or_else(|| bad.clone())?);
    }
    if nums[2] <= 0.0
        || nums[3] <= 0.0
        || nums[5] < -4.0
        || nums[5] > 4.0
        || nums[6] < 1.0
        || nums[6] > 32.0
        || nums[7] < 0.0
        || nums[7] > 8.0
    {
        return Err(bad);
    }
    let tint_v = v.get("tint").ok_or_else(|| bad.clone())?;
    let tint = OpenTint {
        r: val_tint(tint_v, "r", &bad)?,
        g: val_tint(tint_v, "g", &bad)?,
        b: val_tint(tint_v, "b", &bad)?,
    };
    let normal_height = vstr(v, "normalHeightSource")
        .filter(|s| ["alpha", "luminance", "emboss"].contains(s))
        .ok_or_else(|| bad.clone())?
        .to_string();
    let mask = match v.get("placementMask") {
        None | Some(Value::Null) => None,
        Some(m) => {
            let width = vint(m, "width").ok_or_else(|| {
                format!("Decal layer '{name}' contains an invalid UV-island mask.")
            })?;
            let height = vint(m, "height").ok_or_else(|| {
                format!("Decal layer '{name}' contains an invalid UV-island mask.")
            })?;
            let keys = tile_keys(
                m,
                "tileKeys",
                PROJECT_TILE_SIZE,
                width,
                height,
                "The unit painter project contains invalid or duplicate tile keys.",
            )?;
            let file = vstr(m, "filePath")
                .map(normalize_pack_path)
                .ok_or_else(|| {
                    format!("Decal layer '{name}' contains an invalid UV-island mask.")
                })?;
            if !safe_pack_path(&file) || vstr(m, "encoding") != Some("zstd") {
                return Err(format!(
                    "Decal layer '{name}' contains an invalid UV-island mask."
                ));
            }
            Some(ParsedMask {
                width,
                height,
                keys,
                file,
            })
        }
    };
    let file = vstr(v, "filePath")
        .map(normalize_pack_path)
        .ok_or_else(|| bad.clone())?;
    if !safe_pack_path(&file) || vstr(v, "encoding") != Some("zstd") {
        return Err(bad);
    }
    Ok(ParsedDecal {
        target,
        normal,
        source_name,
        source_width,
        source_height,
        center_u: nums[0],
        center_v: nums[1],
        width_u: nums[2],
        height_v: nums[3],
        rotation: nums[4],
        tint_enabled: vbool(v, "tintEnabled").ok_or_else(|| bad.clone())?,
        tint,
        affect_normal: vbool(v, "affectNormal").ok_or_else(|| bad.clone())?,
        normal_strength: nums[5],
        normal_height,
        bevel: nums[6],
        softness: nums[7],
        flip_x: vbool(v, "flipX").unwrap_or(false),
        flip_y: vbool(v, "flipY").unwrap_or(false),
        file,
        mask,
    })
}
fn val_tint(v: &Value, key: &str, error: &str) -> Result<i64, String> {
    let n = v
        .get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 255.0)
        .ok_or_else(|| error.to_string())?;
    Ok(n.round() as i64)
}

fn read_open_project(pack_path: &str) -> Result<(PainterOpenResult, Vec<Vec<u8>>), CommandError> {
    let path = absolute_path(pack_path.trim(), cfg!(windows))
        .unwrap_or_else(|_| pack_path.trim().to_string());
    let no_manifest = || PainterOpenResult {
        success: false,
        error: Some("This pack is not an editable WHMM unit-painter project.".into()),
        pack_path: None,
        project: None,
    };
    let index = match PackReader::open(&path, PackGame::Wh3, 512 * 1024 * 1024) {
        Ok(reader) => reader,
        Err(error) => {
            if std::fs::metadata(&path).is_err() {
                return Ok((no_manifest(), Vec::new()));
            }
            return Ok((
                PainterOpenResult {
                    success: false,
                    error: Some(error.to_string()),
                    pack_path: None,
                    project: None,
                },
                Vec::new(),
            ));
        }
    };
    let index_entry = index.index().entries.iter().enumerate().find(|(_, entry)| {
        entry
            .name
            .replace('/', "\\")
            .eq_ignore_ascii_case(PROJECT_MANIFEST)
    });
    let Some((manifest_index, manifest_entry)) = index_entry else {
        return Ok((no_manifest(), Vec::new()));
    };
    if manifest_entry.file_size == 0 || manifest_entry.file_size > 1024 * 1024 {
        return Ok((
            PainterOpenResult {
                success: false,
                error: Some("The unit painter project manifest has an invalid size.".into()),
                pack_path: None,
                project: None,
            },
            Vec::new(),
        ));
    }
    let manifest_payload = match index.read_payload(manifest_index, 1024 * 1024) {
        Ok(v) => v,
        Err(_) => {
            return Ok((
                PainterOpenResult {
                    success: false,
                    error: Some("The unit painter project manifest could not be read.".into()),
                    pack_path: None,
                    project: None,
                },
                Vec::new(),
            ));
        }
    };
    let manifest_text = String::from_utf8_lossy(&manifest_payload);
    let mut parsed = match parse_manifest(&manifest_text) {
        Ok(v) => v,
        Err(error) => {
            return Ok((
                PainterOpenResult {
                    success: false,
                    error: Some(error),
                    pack_path: None,
                    project: None,
                },
                Vec::new(),
            ));
        }
    };
    if parsed
        .layers
        .iter()
        .any(|layer| layer.textures.len() > MAX_TEXTURES)
    {
        return Ok((
            PainterOpenResult {
                success: false,
                error: Some(format!(
                    "Each unit-painter layer may contain at most {MAX_TEXTURES} painted textures."
                )),
                pack_path: None,
                project: None,
            },
            Vec::new(),
        ));
    }
    let mut output_buffers = Vec::new();
    let mut total = 0usize;
    let mut output_layers = Vec::new();
    for layer in parsed.layers.drain(..) {
        let mut textures = Vec::new();
        for texture in layer.textures {
            let Some(payload_index) = index
                .index()
                .entries
                .iter()
                .position(|entry| entry.name == texture.file)
            else {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter layer texture '{}' is missing.",
                        texture.file
                    )),
                    Vec::new(),
                ));
            };
            let Ok(compressed) = index.read_payload(payload_index, MAX_TOTAL_BYTES as u64) else {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter layer texture '{}' is missing.",
                        texture.file
                    )),
                    Vec::new(),
                ));
            };
            let expected = match texture.keys.len().checked_mul(PROJECT_TILE_BYTES) {
                Some(n) => n,
                None => {
                    return Ok((
                        painter_open_error("The saved unit painter project is too large."),
                        Vec::new(),
                    ));
                }
            };
            total = total.saturating_add(expected);
            if total > MAX_TOTAL_BYTES {
                return Ok((
                    painter_open_error("The saved unit painter project is too large."),
                    Vec::new(),
                ));
            }
            let decoded = whmm_core::zstd_codec::decompress(&compressed).map_err(|_| {
                CommandError::invalid_args("The saved painter tile count is invalid.")
            })?;
            if decoded.len() != expected {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter tiles decoded to {} bytes; expected {}.",
                        decoded.len(),
                        expected
                    )),
                    Vec::new(),
                ));
            }
            let mut tiles = Vec::new();
            for (tile_index, key) in texture.keys.iter().enumerate() {
                let start = tile_index * PROJECT_TILE_BYTES;
                let bytes = decoded[start..start + PROJECT_TILE_BYTES].to_vec();
                let index = output_buffers.len();
                output_buffers.push(bytes);
                tiles.push(OpenTile {
                    key: *key,
                    rgba_bytes: BufferRef { buffer: index },
                });
            }
            textures.push(OpenTexture {
                source_virtual_path: texture.source,
                width: texture.width,
                height: texture.height,
                tiles,
            });
        }
        let decal = if let Some(decal) = layer.decal {
            let Some(entry_index) = index
                .index()
                .entries
                .iter()
                .position(|entry| entry.name == decal.file)
            else {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter decal '{}' is missing.",
                        decal.file
                    )),
                    Vec::new(),
                ));
            };
            let Ok(compressed) = index.read_payload(entry_index, MAX_TOTAL_BYTES as u64) else {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter decal '{}' is missing.",
                        decal.file
                    )),
                    Vec::new(),
                ));
            };
            let expected = decal
                .source_width
                .checked_mul(decal.source_height)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| {
                    CommandError::invalid_args("The saved painter decal dimensions are invalid.")
                })?;
            let decoded = whmm_core::zstd_codec::decompress(&compressed).map_err(|_| {
                CommandError::invalid_args("The saved painter decal dimensions are invalid.")
            })?;
            if decoded.len() != expected {
                return Ok((
                    painter_open_error(format!(
                        "The saved painter decal decoded to {} bytes; expected {}.",
                        decoded.len(),
                        expected
                    )),
                    Vec::new(),
                ));
            }
            total = total.saturating_add(decoded.len());
            let source_index = output_buffers.len();
            output_buffers.push(decoded);
            let mask = if let Some(mask) = decal.mask {
                let Some(entry_index) = index
                    .index()
                    .entries
                    .iter()
                    .position(|entry| entry.name == mask.file)
                else {
                    return Ok((
                        painter_open_error(format!(
                            "The saved painter decal mask '{}' is missing.",
                            mask.file
                        )),
                        Vec::new(),
                    ));
                };
                let Ok(compressed) = index.read_payload(entry_index, MAX_TOTAL_BYTES as u64) else {
                    return Ok((
                        painter_open_error(format!(
                            "The saved painter decal mask '{}' is missing.",
                            mask.file
                        )),
                        Vec::new(),
                    ));
                };
                let expected = mask.keys.len() * MASK_TILE_BYTES;
                let decoded = whmm_core::zstd_codec::decompress(&compressed).map_err(|_| {
                    CommandError::invalid_args(
                        "The saved painter decal mask tile count is invalid.",
                    )
                })?;
                if decoded.len() != expected {
                    return Ok((
                        painter_open_error(format!(
                            "The saved painter decal mask decoded to {} bytes; expected {}.",
                            decoded.len(),
                            expected
                        )),
                        Vec::new(),
                    ));
                }
                total = total.saturating_add(decoded.len());
                let mut tiles = Vec::new();
                for (i, key) in mask.keys.iter().enumerate() {
                    let index = output_buffers.len();
                    output_buffers
                        .push(decoded[i * MASK_TILE_BYTES..(i + 1) * MASK_TILE_BYTES].to_vec());
                    tiles.push(OpenMaskTile {
                        key: *key,
                        mask_bytes: BufferRef { buffer: index },
                    });
                }
                Some(OpenMask {
                    width: mask.width,
                    height: mask.height,
                    tiles,
                })
            } else {
                None
            };
            if total > MAX_TOTAL_BYTES {
                return Ok((
                    painter_open_error("The saved unit painter project is too large."),
                    Vec::new(),
                ));
            }
            Some(OpenDecal {
                target_source_virtual_path: decal.target,
                normal_source_virtual_path: decal.normal,
                source_name: decal.source_name,
                source_width: decal.source_width,
                source_height: decal.source_height,
                source_rgba_bytes: BufferRef {
                    buffer: source_index,
                },
                center_u: decal.center_u,
                center_v: decal.center_v,
                width_u: decal.width_u,
                height_v: decal.height_v,
                rotation_deg: decal.rotation,
                tint_enabled: decal.tint_enabled,
                tint: decal.tint,
                affect_normal: decal.affect_normal,
                normal_strength: decal.normal_strength,
                normal_height_source: decal.normal_height,
                normal_bevel_px: decal.bevel,
                normal_softness_px: decal.softness,
                flip_x: decal.flip_x,
                flip_y: decal.flip_y,
                placement_mask: mask,
            })
        } else {
            None
        };
        output_layers.push(OpenLayer {
            id: layer.id,
            name: layer.name,
            visible: layer.visible,
            opacity: layer.opacity,
            kind: layer.kind,
            textures,
            decal,
        });
    }
    let project = OpenProject {
        format_version: parsed.format_version,
        source_variant_mesh_definition: parsed.source,
        variant_selections: parsed.variants,
        active_layer_id: parsed.active,
        used_color_history: parsed.colors,
        selected_color: parsed.selected,
        faction_scope: parsed.faction,
        layers: output_layers,
    };
    Ok((
        PainterOpenResult {
            success: true,
            error: None,
            pack_path: Some(path),
            project: Some(project),
        },
        output_buffers,
    ))
}
fn painter_open_error(error: impl Into<String>) -> PainterOpenResult {
    PainterOpenResult {
        success: false,
        error: Some(error.into()),
        pack_path: None,
        project: None,
    }
}

impl AssetHostManager {
    pub(crate) async fn open_painter(
        &self,
        args: AssetHostPainterOpenArgs,
    ) -> Result<(PainterOpenResult, Vec<Vec<u8>>), CommandError> {
        let _collect = crate::backend::CollectAfter;
        tokio::task::spawn_blocking(move || read_open_project(&args.pack_path))
            .await
            .map_err(|error| CommandError::new("Error", error.to_string()))?
    }
}

#[cfg(test)]
#[path = "painter/golden_tests.rs"]
mod golden_tests;

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn a_row_value_is_read_like_number() {
        let schema = serde_json::json!({ "definitions": { "t": [{ "version": 1, "fields": [
            { "name": "a", "field_type": "F32", "default_value": "2", "is_key": false },
            { "name": "b", "field_type": "F32", "default_value": "inf", "is_key": false },
            { "name": "c", "field_type": "I32", "default_value": "3", "is_key": false },
        ] }] } });
        let values = HashMap::from([("a", "\u{85}5".to_string()), ("c", "\u{feff}7".to_string())]);
        let (_, row) = schema_row(&schema, "t", &values).unwrap();
        assert!(matches!(row[..], [CellValue::F32(a), CellValue::F32(b), CellValue::I32(7)] if a == 2.0 && b == 0.0), "{row:?}");
    }
}
