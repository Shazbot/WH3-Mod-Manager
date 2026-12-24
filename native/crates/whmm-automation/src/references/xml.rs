//! `getSupportedVisualReferenceDetails` of `visuals/dependencies.ts`: the references of an XML-backed asset with the
//! field that holds each and the variant mesh choice it depends on.
use std::sync::Arc;

use serde::Deserialize;

use whmm_core::js::lower;
use whmm_core::xml_check::{parse_ordered, validate, OrderedNode, ValidateOutcome, XmlError};
use whmm_features::visuals::dependencies::get_supported_visual_dependency_extension;

use super::disk::Record;
use crate::object;
use crate::policy::normalize_pack_file_path;
use crate::value::Value;

/// `VisualReferenceCondition`.
#[derive(Debug)]
pub struct Condition {
    slot_path: String,
    slot_name: Option<String>,
    choice_index: usize,
    parent: Option<Arc<Condition>>,
}

impl Condition {
    pub fn value(&self) -> Value {
        let mut value = object!("slotPath" => &self.slot_path);
        if let Some(name) = &self.slot_name {
            value.set("slotName", name);
        }
        value.set("choiceIndex", self.choice_index);
        if let Some(parent) = &self.parent {
            value.set("parent", parent.value());
        }
        value
    }
}

#[derive(Debug, Clone)]
pub struct Reference {
    pub path: String,
    /// Empty for an unsupported reference.
    pub extension: &'static str,
    pub location: String,
    pub source_field: String,
    pub conditional: Option<Arc<Condition>>,
}

impl Reference {
    pub fn relationship(&self) -> &'static str {
        match self.extension {
            "variantmeshdefinition" => "variant-mesh-reference",
            "wsmodel" => "model",
            "rigid_model_v2" => "geometry",
            "xml.material" => "material",
            _ => "texture",
        }
    }
}

#[derive(Debug, Default)]
pub struct Extraction {
    /// Why the document could not be read.
    pub error: Option<String>,
    pub references: Vec<Reference>,
    pub unsupported: Vec<Reference>,
}

const REFERENCE_FIELDS: [&str; 17] = [
    "animation",
    "definition",
    "file",
    "filename",
    "geometry",
    "material",
    "mesh",
    "model",
    "path",
    "rigid_model",
    "shader",
    "skeleton",
    "source",
    "texture",
    "variant_mesh",
    "variant_mesh_reference",
    "wsmodel",
];

/// `JSON.stringify` of what `XMLValidator.validate` returns for an invalid document.
pub fn validation_error(error: &XmlError) -> String {
    let mut details = object!(
        "code" => error.code,
        "msg" => Value::utf16(&error.msg),
        "line" => error.line,
    );
    if let Some(column) = error.col {
        details.set("col", column);
    }
    object!("err" => details).to_json()
}

/// `/(?:^|\\)[^\\]+\.[a-z0-9_]+$/i`
fn has_extension(path: &str) -> bool {
    let leaf = path.rsplit('\\').next().unwrap_or(path);
    leaf.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && !extension.is_empty()
            && extension
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConditionRecord {
    slot_path: String,
    slot_name: Option<String>,
    choice_index: usize,
    parent: Option<Box<ConditionRecord>>,
}

impl ConditionRecord {
    fn condition(self) -> Arc<Condition> {
        Arc::new(Condition {
            slot_path: self.slot_path,
            slot_name: self.slot_name,
            choice_index: self.choice_index,
            parent: self.parent.map(|parent| parent.condition()),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReferenceRecord {
    path: String,
    extension: Option<String>,
    location: String,
    source_field: String,
    conditional: Option<ConditionRecord>,
}

impl ReferenceRecord {
    fn reference(self, extension: &'static str) -> Reference {
        Reference {
            path: self.path,
            extension,
            location: self.location,
            source_field: self.source_field,
            conditional: self.conditional.map(ConditionRecord::condition),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtractionRecord {
    valid: bool,
    error: Option<String>,
    references: Vec<ReferenceRecord>,
    unsupported_references: Vec<ReferenceRecord>,
}

impl Record for Extraction {
    const KIND: &'static str = "xml";

    fn to_record(&self) -> Value {
        let reference = |reference: &Reference| {
            let mut value = object!("path" => &reference.path);
            if !reference.extension.is_empty() {
                value.set("extension", reference.extension);
            }
            value.set("location", &reference.location);
            value.set("sourceField", &reference.source_field);
            if !reference.extension.is_empty() {
                value.set("relationship", reference.relationship());
            }
            if let Some(condition) = &reference.conditional {
                value.set("conditional", condition.value());
            }
            value
        };
        let mut value = object!(
            "references" => self.references.iter().map(reference).collect::<Vec<_>>(),
            "unsupportedReferences" => self.unsupported.iter().map(reference).collect::<Vec<_>>(),
            "valid" => self.error.is_none(),
        );
        if let Some(error) = &self.error {
            value.set("error", error);
        }
        value
    }

    fn from_record(json: &str) -> Option<Self> {
        let record: ExtractionRecord = serde_json::from_str(json).ok()?;
        if record.valid != record.error.is_none() {
            return None;
        }
        let references = record.references.into_iter().map(|reference| {
            let extension = reference.extension.as_deref()?;
            let extension = [
                "variantmeshdefinition",
                "wsmodel",
                "rigid_model_v2",
                "xml.material",
                "dds",
            ]
            .into_iter()
            .find(|known| *known == extension)?;
            Some(reference.reference(extension))
        });
        Some(Extraction {
            error: record.error,
            references: references.collect::<Option<_>>()?,
            unsupported: record
                .unsupported_references
                .into_iter()
                .map(|reference| reference.reference(""))
                .collect(),
        })
    }
}

impl Extraction {
    /// A conservative size in memory.
    pub(crate) fn bytes(&self) -> u64 {
        let references: usize = self
            .references
            .iter()
            .chain(&self.unsupported)
            .map(|reference| {
                let condition = reference.conditional.as_ref().map_or(0, |condition| {
                    std::mem::size_of::<Condition>()
                        + condition.slot_path.len()
                        + condition.slot_name.as_ref().map_or(0, String::len)
                        + 48
                });
                std::mem::size_of::<Reference>()
                    + reference.path.len()
                    + reference.location.len()
                    + reference.source_field.len()
                    + condition
                    + 48
            })
            .sum();
        (96 + self.error.as_ref().map_or(0, String::len) + references) as u64
    }

    fn add(
        &mut self,
        raw: &str,
        location: String,
        source_field: &str,
        conditional: &Option<Arc<Condition>>,
    ) {
        let path = normalize_pack_file_path(raw);
        if path.is_empty() {
            return;
        }
        let reference = |path: String, extension| Reference {
            path,
            extension,
            location,
            source_field: source_field.to_string(),
            conditional: conditional.clone(),
        };
        match get_supported_visual_dependency_extension(&path) {
            Some(extension) => self.references.push(reference(path, extension.as_str())),
            None => {
                let field = lower(source_field);
                if has_extension(&path)
                    && (path.contains('\\') || REFERENCE_FIELDS.contains(&field.as_str()))
                {
                    self.unsupported.push(reference(path, ""));
                }
            }
        }
    }

    fn visit(
        &mut self,
        node: &OrderedNode,
        index: usize,
        parent: &str,
        inherited: &Option<Arc<Condition>>,
    ) {
        let (name, attrs, children) = match node {
            OrderedNode::Text(text) => {
                // The element the text is in, without its `[n]`.
                let last = parent.rsplit('/').next().unwrap_or(parent);
                let element = last
                    .rfind('[')
                    .filter(|at| {
                        let inner = &last[at + 1..];
                        inner.len() > 1
                            && inner.ends_with(']')
                            && inner[..inner.len() - 1].bytes().all(|b| b.is_ascii_digit())
                    })
                    .map_or(last, |at| &last[..at]);
                self.add(text, format!("{parent}/text()"), element, inherited);
                return;
            }
            OrderedNode::Element {
                name,
                attrs,
                children,
            } => (name, attrs, children),
        };
        let path = format!("{parent}/{name}[{index}]");
        if name == "SLOT" {
            let slot_name = attrs
                .iter()
                .find(|(attr, _)| attr == "name")
                .map(|(_, value)| value.clone());
            let is = |child: &OrderedNode, wanted: &str| matches!(child, OrderedNode::Element { name, .. } if name == wanted);
            let inline = children.iter().filter(|c| is(c, "VARIANT_MESH")).count();
            let (mut inline_choice, mut reference_choice) = (0, inline);
            for (position, child) in children.iter().enumerate() {
                let choice = if is(child, "VARIANT_MESH") {
                    inline_choice += 1;
                    Some(inline_choice - 1)
                } else if is(child, "VARIANT_MESH_REFERENCE") {
                    reference_choice += 1;
                    Some(reference_choice - 1)
                } else {
                    None
                };
                let conditional = match choice {
                    Some(choice_index) => Some(Arc::new(Condition {
                        slot_path: path.clone(),
                        slot_name: slot_name.clone(),
                        choice_index,
                        parent: inherited.clone(),
                    })),
                    None => inherited.clone(),
                };
                self.visit(child, position, &path, &conditional);
            }
            return;
        }
        for (field, value) in attrs {
            self.add(value, format!("{path}/@{field}"), field, inherited);
        }
        for (position, child) in children.iter().enumerate() {
            self.visit(child, position, &path, inherited);
        }
    }
}

pub fn extract(text: &str) -> Extraction {
    let mut extraction = Extraction::default();
    let units: Vec<u16> = text.encode_utf16().collect();
    if let ValidateOutcome::Invalid(error) = validate(&units, false) {
        extraction.error = Some(validation_error(&error));
        return extraction;
    }
    match parse_ordered(text) {
        Ok(nodes) => {
            for (index, node) in nodes.iter().enumerate() {
                extraction.visit(node, index, "", &None);
            }
        }
        Err(error) => extraction.error = Some(error),
    }
    extraction
}
