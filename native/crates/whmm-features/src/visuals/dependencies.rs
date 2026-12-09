//! The pure parts of `src/visuals/dependencies.ts` the main process uses: the reference scan, the faction texture
//! lookup of a material, the supported extensions and the recursive closure over a caller-supplied reader.
//! The headless-only `getSupportedVisualReferenceDetails` (preserveOrder) is not ported.
//!
//! XML options as `dependencyXmlParser`: `parseTagValue: false`, `parseAttributeValue: false`, `processEntities: false`,
//! `trimValues: true`, attribute prefix `@_`, no `isArray`; `parse_tree` is exactly that configuration.
use std::collections::HashSet;

use whmm_core::js::lower;
use whmm_core::xml_check::{parse_tree, XmlValue};

use super::{js_trim, normalize_pack_file_path};

/// `SupportedVisualDependencyExtension`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportedExtension {
    VariantMeshDefinition,
    WsModel,
    RigidModelV2,
    XmlMaterial,
    Dds,
}

impl SupportedExtension {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VariantMeshDefinition => "variantmeshdefinition",
            Self::WsModel => "wsmodel",
            Self::RigidModelV2 => "rigid_model_v2",
            Self::XmlMaterial => "xml.material",
            Self::Dds => "dds",
        }
    }
}

/// `getSupportedVisualDependencyExtension`: checked in this order on the lower-cased path.
pub fn get_supported_visual_dependency_extension(file_path: &str) -> Option<SupportedExtension> {
    let lowered = lower(file_path);
    [
        (".variantmeshdefinition", SupportedExtension::VariantMeshDefinition),
        (".wsmodel", SupportedExtension::WsModel),
        (".rigid_model_v2", SupportedExtension::RigidModelV2),
        (".xml.material", SupportedExtension::XmlMaterial),
        (".dds", SupportedExtension::Dds),
    ]
    .into_iter()
    .find(|(suffix, _)| lowered.ends_with(suffix))
    .map(|(_, extension)| extension)
}

/// `normalizePackFilePathKey`.
pub fn normalize_pack_file_path_key(value: &str) -> String {
    lower(&normalize_pack_file_path(value))
}

fn collect_string_values<'a>(value: &'a XmlValue, output: &mut Vec<&'a str>) {
    match value {
        XmlValue::Str(s) => output.push(s),
        XmlValue::Array(items) => items.iter().for_each(|item| collect_string_values(item, output)),
        XmlValue::Object(o) => o.iter().for_each(|(_, item)| collect_string_values(item, output)),
    }
}

fn parse_dependency_xml(text: &str) -> Option<XmlValue> {
    parse_tree(text, &|_| false).ok()
}

/// `getSupportedVisualReferences`: every string value of the parsed tree, normalized, with a supported extension,
/// deduplicated by key (the first spelling wins). A document that fails to parse has none.
pub fn get_supported_visual_references(text: &str) -> Vec<String> {
    let Some(parsed) = parse_dependency_xml(text) else { return Vec::new() };
    let mut raw_values = Vec::new();
    collect_string_values(&parsed, &mut raw_values);
    let mut references = Vec::new();
    let mut seen = HashSet::new();
    for raw in raw_values {
        let normalized = normalize_pack_file_path(raw);
        if normalized.is_empty() || get_supported_visual_dependency_extension(&normalized).is_none() {
            continue;
        }
        let key = lower(&normalized);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        references.push(normalized);
    }
    references
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisualMaterialFactionTextures {
    pub base_colour_path: Option<String>,
    pub mask_path: Option<String>,
}

/// `getXmlTextValue`: a string trimmed, or the `#text` of an object when it is a string.
fn xml_text_value(value: Option<&XmlValue>) -> String {
    match value {
        Some(XmlValue::Str(s)) => js_trim(s).to_string(),
        Some(XmlValue::Object(o)) => match o.get("#text") {
            Some(XmlValue::Str(s)) => js_trim(s).to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn object_member<'a>(value: Option<&'a XmlValue>, name: &str) -> Option<&'a XmlValue> {
    match value {
        Some(XmlValue::Object(o)) => o.get(name),
        _ => None,
    }
}

/// `getVisualMaterialFactionTextures`: the `t_xml_base_colour` and `t_xml_mask` sources of
/// `material.textures.texture[]` (the last of each slot wins).
pub fn get_visual_material_faction_textures(text: &str) -> Option<VisualMaterialFactionTextures> {
    let parsed = parse_dependency_xml(text)?;
    let textures = object_member(object_member(Some(&parsed), "material"), "textures");
    let entries: Vec<&XmlValue> = match object_member(textures, "texture") {
        Some(XmlValue::Array(items)) => items.iter().collect(),
        Some(XmlValue::Str(s)) if s.is_empty() => Vec::new(),
        Some(other) => vec![other],
        None => Vec::new(),
    };
    let mut result = VisualMaterialFactionTextures::default();
    for entry in entries {
        let XmlValue::Object(entry) = entry else { continue };
        let slot = lower(&xml_text_value(entry.get("slot")));
        let source = normalize_pack_file_path(&xml_text_value(entry.get("source")));
        if source.is_empty() {
            continue;
        }
        if slot == "t_xml_base_colour" {
            result.base_colour_path = Some(source.clone());
        }
        if slot == "t_xml_mask" {
            result.mask_path = Some(source);
        }
    }
    (result.base_colour_path.is_some() || result.mask_path.is_some()).then_some(result)
}

/// `ResolvedVisualDependency`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedVisualDependency {
    pub resolved_path: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisualDependencyClosure {
    pub paths: Vec<String>,
    pub missing: Vec<String>,
}

fn can_contain_supported_visual_references(file_path: &str) -> bool {
    matches!(
        get_supported_visual_dependency_extension(file_path),
        Some(SupportedExtension::VariantMeshDefinition | SupportedExtension::WsModel | SupportedExtension::XmlMaterial)
    )
}

/// `collectVisualDependencyClosure`: a FIFO walk from `root_path`. `read_asset` gets the requested path and returns the
/// resolved path and text, or nothing. Resolved paths are deduplicated by key (the first wins), so cycles end.
pub fn collect_visual_dependency_closure(
    root_path: &str,
    mut read_asset: impl FnMut(&str) -> Option<ResolvedVisualDependency>,
) -> VisualDependencyClosure {
    let normalized_root = normalize_pack_file_path(root_path);
    if normalized_root.is_empty() || get_supported_visual_dependency_extension(&normalized_root).is_none() {
        let missing = if normalized_root.is_empty() { Vec::new() } else { vec![normalized_root] };
        return VisualDependencyClosure { paths: Vec::new(), missing };
    }
    let mut queue = std::collections::VecDeque::from([normalized_root]);
    let mut queued_or_read = HashSet::new();
    let mut resolved_paths = HashSet::new();
    let mut result = VisualDependencyClosure::default();
    while let Some(requested_path) = queue.pop_front() {
        let requested_key = normalize_pack_file_path_key(&requested_path);
        if requested_key.is_empty() || !queued_or_read.insert(requested_key) {
            continue;
        }
        let Some(asset) = read_asset(&requested_path) else {
            result.missing.push(requested_path);
            continue;
        };
        let resolved_path = normalize_pack_file_path(&asset.resolved_path);
        let resolved_key = normalize_pack_file_path_key(&resolved_path);
        if resolved_path.is_empty()
            || resolved_key.is_empty()
            || get_supported_visual_dependency_extension(&resolved_path).is_none()
        {
            result.missing.push(requested_path);
            continue;
        }
        if !resolved_paths.insert(resolved_key) {
            continue;
        }
        result.paths.push(resolved_path.clone());
        let Some(text) = asset.text.filter(|t| !t.is_empty()) else { continue };
        if !can_contain_supported_visual_references(&resolved_path) {
            continue;
        }
        for reference in get_supported_visual_references(&text) {
            let reference_key = normalize_pack_file_path_key(&reference);
            if !reference_key.is_empty() && !queued_or_read.contains(&reference_key) {
                queue.push_back(reference);
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn extensions_are_checked_in_order_on_the_lower_cased_path() {
        let ext = |p: &str| get_supported_visual_dependency_extension(p).map(SupportedExtension::as_str);
        assert_eq!(ext("A\\B.VariantMeshDefinition"), Some("variantmeshdefinition"));
        assert_eq!(ext("a.wsmodel"), Some("wsmodel"));
        assert_eq!(ext("a.rigid_model_v2"), Some("rigid_model_v2"));
        assert_eq!(ext("a.XML.MATERIAL"), Some("xml.material"));
        assert_eq!(ext("a.dds"), Some("dds"));
        assert_eq!(ext("a.material"), None);
        assert_eq!(ext("a.dds "), None);
        assert_eq!(ext(""), None);
    }

    #[test]
    fn references_are_string_values_in_tree_order_deduplicated_by_key() {
        let text = "<?xml version=\"1.0\"?><m a=\"x/First.dds\"><t>b\\Second.wsmodel</t><u v=\"FIRST.dds\">c.rigid_model_v2</u>\
                    <skip>a.shader</skip><t>d.dds</t></m>";
        // m's keys by first occurrence: t (two values, one array), u, skip, then the attributes of m. The ?xml tag
        // comes first but has no supported values; u's own value "c.rigid_model_v2" precedes its attribute.
        assert_eq!(
            get_supported_visual_references(text),
            ["b\\Second.wsmodel", "d.dds", "c.rigid_model_v2", "FIRST.dds", "x\\First.dds"]
        );
    }

    #[test]
    fn unparsable_text_has_no_references_or_textures() {
        assert!(get_supported_visual_references("<a><!-- x").is_empty());
        assert_eq!(get_visual_material_faction_textures("<a><!-- x"), None);
        assert!(get_supported_visual_references("").is_empty());
        // Entities stay as written and the value is normalized, so this one is not a path with a supported extension.
        assert!(get_supported_visual_references("<a>x&amp;.dds&lt;</a>").is_empty());
    }

    fn material(slots: &[(&str, &str)]) -> String {
        let entries: String =
            slots.iter().map(|(s, p)| format!("<texture><slot>{s}</slot><source>{p}</source></texture>")).collect();
        format!("<material><textures>{entries}</textures></material>")
    }

    #[test]
    fn faction_textures_take_the_last_entry_of_each_slot() {
        let both =
            material(&[("T_XML_BASE_COLOUR", " a/Base.dds "), ("t_xml_mask", "m.dds"), ("t_xml_mask", "m2.dds")]);
        assert_eq!(
            get_visual_material_faction_textures(&both),
            Some(VisualMaterialFactionTextures {
                base_colour_path: Some("a\\Base.dds".to_string()),
                mask_path: Some("m2.dds".to_string())
            })
        );
        let one = material(&[("t_xml_mask", "m.dds"), ("other", "o.dds"), ("t_xml_base_colour", "")]);
        assert_eq!(
            get_visual_material_faction_textures(&one),
            Some(VisualMaterialFactionTextures { base_colour_path: None, mask_path: Some("m.dds".to_string()) })
        );
        assert_eq!(get_visual_material_faction_textures(&material(&[("other", "o.dds")])), None);
        // A single texture is not an array; an empty or missing section has none.
        let single = "<material><textures><texture><slot>t_xml_mask</slot><source>m.dds</source></texture></textures></material>";
        assert!(get_visual_material_faction_textures(single).is_some());
        assert_eq!(get_visual_material_faction_textures("<material><textures/></material>"), None);
        assert_eq!(get_visual_material_faction_textures("<other/>"), None);
        assert_eq!(get_visual_material_faction_textures("<material/>"), None);
    }

    fn reader(files: &[(&str, &str, &str)]) -> impl FnMut(&str) -> Option<ResolvedVisualDependency> {
        let files: HashMap<String, (String, String)> = files
            .iter()
            .map(|(req, res, text)| (normalize_pack_file_path_key(req), (res.to_string(), text.to_string())))
            .collect();
        move |path| {
            files.get(&normalize_pack_file_path_key(path)).map(|(res, text)| ResolvedVisualDependency {
                resolved_path: res.clone(),
                text: Some(text.clone()).filter(|t| !t.is_empty()),
            })
        }
    }

    #[test]
    fn closure_is_a_deduplicated_fifo_walk() {
        let files = [
            (
                "v\\root.variantmeshdefinition",
                "v\\Root.variantmeshdefinition",
                "<a m=\"v/a.wsmodel\" n=\"v/b.wsmodel\" d=\"v/gone.dds\"/>",
            ),
            ("v\\a.wsmodel", "v\\a.wsmodel", "<m>v/c.xml.material</m><x>v/root.variantmeshdefinition</x>"),
            ("v\\b.wsmodel", "v\\A.WSMODEL", "<m>v/d.dds</m>"),
            ("v\\c.xml.material", "v\\c.xml.material", "<t>v/d.dds</t>"),
            ("v\\d.dds", "v\\d.dds", "not xml, and dds is never scanned"),
        ];
        let closure = collect_visual_dependency_closure("/v/root.variantmeshdefinition", reader(&files));
        // b resolves to the same file as a (first wins, silently dropped); gone.dds is missing; d is read once.
        assert_eq!(closure.paths, ["v\\Root.variantmeshdefinition", "v\\a.wsmodel", "v\\c.xml.material", "v\\d.dds"]);
        assert_eq!(closure.missing, ["v\\gone.dds"]);
    }

    #[test]
    fn closure_root_and_unsupported_resolutions() {
        let none = |_: &str| None;
        assert_eq!(collect_visual_dependency_closure("", none), VisualDependencyClosure::default());
        assert_eq!(
            collect_visual_dependency_closure("a/b.txt", none),
            VisualDependencyClosure { paths: vec![], missing: vec!["a\\b.txt".to_string()] }
        );
        assert_eq!(
            collect_visual_dependency_closure("a/b.wsmodel", none),
            VisualDependencyClosure { paths: vec![], missing: vec!["a\\b.wsmodel".to_string()] }
        );
        // A resolved path with an unsupported extension is missing under the requested spelling.
        let files = [("a\\b.wsmodel", "a\\b.txt", "")];
        let closure = collect_visual_dependency_closure("a\\b.wsmodel", reader(&files));
        assert_eq!(closure, VisualDependencyClosure { paths: vec![], missing: vec!["a\\b.wsmodel".to_string()] });
        // rigid_model_v2 and dds results are kept but not scanned.
        let files = [("a\\b.rigid_model_v2", "a\\b.rigid_model_v2", "<x>c.dds</x>")];
        let closure = collect_visual_dependency_closure("a\\b.rigid_model_v2", reader(&files));
        assert_eq!(closure.paths, ["a\\b.rigid_model_v2"]);
        assert!(closure.missing.is_empty());
    }
}
