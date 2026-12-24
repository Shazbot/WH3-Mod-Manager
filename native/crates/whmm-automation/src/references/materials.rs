//! The XML readers of `materials.ts` (WS models and their materials) and the walk back from a model to the roots that
//! load it.
use std::collections::{HashMap, HashSet};

use whmm_core::js::is_js_whitespace;
use whmm_core::xml_check::{parse_tree, validate, ValidateOutcome, XmlValue};

use super::graph::{Edge, Node};
use super::rows::diagnostic;
use super::xml::validation_error;
use crate::object;
use crate::value::Value;

pub struct Binding {
    pub lod_index: Option<f64>,
    pub part_index: Option<f64>,
    pub material_path: String,
    pub location: String,
    pub invalid: bool,
}

pub struct WsModel {
    pub geometry_path: Option<String>,
    pub bindings: Vec<Binding>,
    pub diagnostics: Vec<Value>,
}

pub struct WsTexture {
    pub slot_name: String,
    pub type_id: Option<u32>,
    pub type_name: String,
    pub recognized: bool,
    pub path: String,
    pub source_location: String,
}

pub struct WsMaterial {
    pub name: String,
    pub shader_path: String,
    pub alpha: bool,
    pub textures: Vec<WsTexture>,
    pub parameters: Vec<Value>,
    pub diagnostics: Vec<Value>,
}

fn member<'a>(value: Option<&'a XmlValue>, name: &str) -> Option<&'a XmlValue> {
    match value {
        Some(XmlValue::Object(object)) => object.get(name),
        _ => None,
    }
}

/// `record(value)`: an element with children or attributes.
fn record(value: Option<&XmlValue>) -> Option<&XmlValue> {
    value.filter(|value| matches!(value, XmlValue::Object(_)))
}

fn as_array(value: Option<&XmlValue>) -> Vec<&XmlValue> {
    match value {
        None => Vec::new(),
        Some(XmlValue::Array(items)) => items.iter().collect(),
        Some(other) => vec![other],
    }
}

fn js_trim(text: &str) -> String {
    text.trim_matches(|c: char| u16::try_from(u32::from(c)).is_ok_and(is_js_whitespace))
        .to_string()
}

/// `textValue`.
fn text_value(value: Option<&XmlValue>) -> String {
    match value {
        Some(XmlValue::Str(text)) => js_trim(text),
        Some(XmlValue::Object(object)) => match object.get("#text") {
            Some(XmlValue::Str(text)) => js_trim(text),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The document, or the code and message of why it could not be read.
fn parse(text: &str, invalid: &str, path: &str) -> std::result::Result<XmlValue, Value> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if let ValidateOutcome::Invalid(error) = validate(&units, false) {
        return Err(diagnostic(invalid, validation_error(&error), Some(path)));
    }
    parse_tree(text, &|_| false).map_err(|error| diagnostic(invalid, error, Some(path)))
}

/// `inspectWsModelBindings`.
pub fn inspect_wsmodel(text: &str, path: &str) -> WsModel {
    let empty = |diagnostic| WsModel {
        geometry_path: None,
        bindings: Vec::new(),
        diagnostics: vec![diagnostic],
    };
    let parsed = match parse(text, "INVALID_WSMODEL_XML", path) {
        Ok(parsed) => parsed,
        Err(error) => return empty(error),
    };
    let Some(root) = record(member(Some(&parsed), "model")) else {
        return empty(diagnostic(
            "INVALID_WSMODEL_ROOT",
            "WS model XML has no /model root",
            Some(path),
        ));
    };
    let geometry: Vec<String> = as_array(member(Some(root), "geometry"))
        .into_iter()
        .map(|value| text_value(Some(value)))
        .filter(|value| !value.is_empty())
        .collect();
    let mut diagnostics = Vec::new();
    if geometry.len() != 1 {
        diagnostics.push(diagnostic(
            "INVALID_WSMODEL_GEOMETRY",
            format!(
                "Expected one /model/geometry path; found {}",
                geometry.len()
            ),
            Some(path),
        ));
    }
    let materials = record(member(Some(root), "materials"));
    let bindings = as_array(member(materials, "material"))
        .into_iter()
        .enumerate()
        .map(|(index, raw)| {
            let item = record(Some(raw));
            let number = |name: &str| match member(item, name) {
                Some(XmlValue::Str(text))
                    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    text.parse::<f64>().ok()
                }
                _ => None,
            };
            let lod_index = number("@_lod_index");
            let part_index = number("@_part_index");
            let material_path = text_value(item);
            let reason = if lod_index.is_none() || part_index.is_none() {
                Some("lod_index and part_index must be non-negative integers")
            } else if material_path.is_empty() {
                Some("material path is empty")
            } else {
                None
            };
            if let Some(reason) = reason {
                diagnostics.push(diagnostic(
                    "INVALID_WSMODEL_BINDING",
                    format!("Material binding {index}: {reason}"),
                    Some(path),
                ));
            }
            Binding {
                lod_index,
                part_index,
                material_path,
                location: format!("/model/materials/material[{index}]"),
                invalid: reason.is_some(),
            }
        })
        .collect();
    WsModel {
        geometry_path: geometry.first().filter(|_| geometry.len() == 1).cloned(),
        bindings,
        diagnostics,
    }
}

/// `wsTextureType`.
fn texture_type(slot: &str) -> (Option<u32>, String, bool) {
    let known = match slot.to_lowercase().as_str() {
        "diffuse" | "t_xml_diffuse" => Some((0, "Diffuse")),
        "normal" | "t_xml_normal" => Some((1, "Normal")),
        "mask" | "t_xml_mask" => Some((3, "Mask")),
        "ambient_occlusion" | "t_xml_ao" => Some((5, "Ambient_occlusion")),
        "tiling_dirt_uv2" => Some((7, "Tiling_dirt_uv2")),
        "skin_mask" => Some((10, "Skin_mask")),
        "specular" | "t_xml_specular" => Some((11, "Specular")),
        "gloss" | "t_xml_gloss" => Some((12, "Gloss")),
        "decal_dirtmap" => Some((13, "Decal_dirtmap")),
        "decal_dirtmask" => Some((14, "Decal_dirtmask")),
        "decal_mask" => Some((15, "Decal_mask")),
        "diffuse_damage" => Some((17, "Diffuse_damage")),
        "t_xml_base_colour" | "base_colour" => Some((27, "BaseColour")),
        "t_xml_material_map" | "material_map" => Some((29, "MaterialMap")),
        "t_xml_blood_map" => Some((1001, "Blood")),
        "t_xml_distortion" => Some((1002, "Distortion")),
        "t_xml_distortion_noise" => Some((1003, "DistortionNoise")),
        "t_xml_emissive_texture" => Some((1004, "Emissive")),
        "t_xml_emissive_distortion" => Some((1005, "EmissiveDistortion")),
        _ => None,
    };
    match known {
        Some((id, name)) => (Some(id), name.to_string(), true),
        None => {
            let name = if slot.is_empty() { "unknown" } else { slot };
            (None, name.to_string(), false)
        }
    }
}

/// `parseWsMaterial`.
pub fn parse_ws_material(text: &str, path: &str) -> WsMaterial {
    let empty = |diagnostic| WsMaterial {
        name: String::new(),
        shader_path: String::new(),
        alpha: false,
        textures: Vec::new(),
        parameters: Vec::new(),
        diagnostics: vec![diagnostic],
    };
    let parsed = match parse(text, "INVALID_WSMODEL_MATERIAL_XML", path) {
        Ok(parsed) => parsed,
        Err(error) => return empty(error),
    };
    let Some(root) = record(member(Some(&parsed), "material")) else {
        return empty(diagnostic(
            "INVALID_WSMODEL_MATERIAL_ROOT",
            "XML material has no /material root",
            Some(path),
        ));
    };
    let name = text_value(member(Some(root), "name"));
    let shader_path = text_value(member(Some(root), "shader"));
    let textures = as_array(member(record(member(Some(root), "textures")), "texture"))
        .into_iter()
        .enumerate()
        .map(|(index, raw)| {
            let texture = record(Some(raw));
            let slot_name = text_value(member(texture, "slot"));
            let mut path = text_value(member(texture, "source"));
            if path.is_empty() {
                path = text_value(texture);
            }
            let (type_id, type_name, recognized) = texture_type(&slot_name);
            WsTexture {
                slot_name,
                type_id,
                type_name,
                recognized,
                path,
                source_location: format!("/material/textures/texture[{index}]"),
            }
        })
        .collect();
    let parameters = as_array(member(record(member(Some(root), "params")), "param"))
        .into_iter()
        .map(|raw| {
            let parameter = record(Some(raw));
            let value = |name: &str| text_value(member(parameter, name));
            object!("name" => value("name"), "type" => value("type"), "value" => value("value"))
        })
        .collect();
    WsMaterial {
        alpha: name.to_lowercase().contains("alpha_on"),
        name,
        shader_path,
        textures,
        parameters,
        diagnostics: Vec::new(),
    }
}

/// A path from a root to a model: node and edge positions in the graph, root first.
#[derive(Clone)]
pub struct Chain {
    pub nodes: Vec<usize>,
    pub edges: Vec<usize>,
}

pub struct Budget {
    pub remaining: usize,
    pub exceeded: bool,
}

/// The parts of a graph the walk back needs.
pub struct Incoming<'g> {
    pub node_index: HashMap<&'g str, usize>,
    /// Edges by their target, in graph order.
    pub edges_to: HashMap<&'g str, Vec<usize>>,
    pub edges: &'g [Edge],
    pub roots: HashSet<&'g str>,
}

impl<'g> Incoming<'g> {
    pub fn new(nodes: &'g [Node], edges: &'g [Edge], roots: &'g [String]) -> Self {
        let mut edges_to: HashMap<&str, Vec<usize>> = HashMap::new();
        for (position, edge) in edges.iter().enumerate() {
            edges_to
                .entry(edge.target.as_str())
                .or_default()
                .push(position);
        }
        Self {
            node_index: nodes
                .iter()
                .enumerate()
                .map(|(position, node)| (node.id.as_str(), position))
                .collect(),
            edges_to,
            edges,
            roots: roots.iter().map(String::as_str).collect(),
        }
    }

    /// `chainFor`, without recursion: a path can be as long as the graph has nodes.
    pub fn chains(&self, id: &'g str, limit: usize, budget: &mut Budget) -> Vec<Chain> {
        struct Frame<'g> {
            id: &'g str,
            node: usize,
            next: usize,
            output: Vec<Chain>,
        }
        let mut stack: Vec<Frame<'g>> = Vec::new();
        let mut on_stack: HashSet<&'g str> = HashSet::new();
        // The frame for a node, or none where the recursion returns nothing at once.
        let enter = |id: &'g str,
                     on_stack: &mut HashSet<&'g str>,
                     budget: &mut Budget|
         -> Option<Frame<'g>> {
            if on_stack.contains(id) || budget.exceeded {
                return None;
            }
            if budget.remaining == 0 {
                budget.exceeded = true;
                return None;
            }
            budget.remaining -= 1;
            let node = *self.node_index.get(id)?;
            on_stack.insert(id);
            let output = match self.roots.contains(id) {
                true => vec![Chain {
                    nodes: vec![node],
                    edges: Vec::new(),
                }],
                false => Vec::new(),
            };
            Some(Frame {
                id,
                node,
                next: 0,
                output,
            })
        };
        stack.extend(enter(id, &mut on_stack, budget));
        // The chains a finished child returned, with the edge that led to it.
        let mut returned: Option<Vec<Chain>> = None;
        while let Some(frame) = stack.last_mut() {
            let incoming = self.edges_to.get(frame.id).map_or(&[][..], Vec::as_slice);
            if let Some(parents) = returned.take() {
                let edge = incoming[frame.next - 1];
                for parent in parents {
                    if frame.output.len() >= limit {
                        break;
                    }
                    let mut chain = parent;
                    chain.nodes.push(frame.node);
                    chain.edges.push(edge);
                    frame.output.push(chain);
                }
            }
            if frame.next < incoming.len() && frame.output.len() < limit && !budget.exceeded {
                let source = self.edges[incoming[frame.next]].source.as_str();
                frame.next += 1;
                match enter(source, &mut on_stack, budget) {
                    Some(child) => stack.push(child),
                    None => returned = Some(Vec::new()),
                }
                continue;
            }
            on_stack.remove(frame.id);
            let done = stack.pop();
            returned = done.map(|frame| frame.output);
        }
        let mut chains = returned.unwrap_or_default();
        chains.truncate(limit);
        chains
    }
}
