//! The RMV2 (`.rigid_model_v2`) layouts the asset tools read: a port of `packCore/rmv2Codec.ts`, which is the
//! reference for every check, message and error detail. Every count, offset and size comes from an untrusted file.
//!
//! Deliberate differences from the TypeScript codec, all for models in the vanilla packs: non-finite UVs are counted
//! and left out of the UV ranges instead of failing the model; `tree_billboard_material` (89) parts are read, with
//! indices before 12-byte vertices that run past the section and counts in the LOD totals; and the 88-byte
//! `weighted_texture_blend` (96) terrain material makes its part unsupported instead of failing the model. Vertex
//! format 6 holds packed normals at 16 and its UV at 28, not four floats and a UV at 32.
//!
//! [`parse_rmv2`] reads a whole model, [`parse_rmv2_texture_metadata`] only the parts that name textures (through a
//! [`RangeSource`]), and [`compare_part_geometry`] counts the geometry differences of two parts.

mod geometry;
mod material;
mod metadata;
mod model;
mod read;

#[cfg(test)]
mod testmodel;
#[cfg(test)]
mod tests;

pub use geometry::{compare_part_geometry, GeometryChanges, UvRange};
pub use material::{
    material_layout, material_name, param_name, resolve_material_type, resolve_texture_type,
    texture_name, AlphaMode, MaterialLayout, ParamKind, Texture, TypeInput, WEIGHTED_FIXED_SIZE,
};
pub use metadata::{
    parse_rmv2_texture_metadata, MetadataError, MetadataFile, MetadataLimits, MetadataPart,
    RangeSource,
};
pub use model::{parse_rmv2, Lod, Model, ParseOptions, Part, Span};

use crate::json::Json;

/// `Rmv2CodecError`: `unsupported` is its `UNSUPPORTED` code, else `MALFORMED`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rmv2Error {
    pub unsupported: bool,
    pub message: String,
    pub details: Json,
}

impl Rmv2Error {
    pub fn code(&self) -> &'static str {
        match self.unsupported {
            true => "UNSUPPORTED",
            false => "MALFORMED",
        }
    }
}

impl std::fmt::Display for Rmv2Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Rmv2Error {}

pub type Result<T> = std::result::Result<T, Rmv2Error>;
