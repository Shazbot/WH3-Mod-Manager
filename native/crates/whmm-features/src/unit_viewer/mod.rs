//! Unit Viewer data (S3c): the 45 tables kept as chunks ([`extract`]), the model assembled from them ([`assemble`]),
//! one unit as each mod changes it ([`variants`]),
//! the Visuals tab's part list ([`parts`]) and the vanilla core disk cache ([`cache`]).
pub mod assemble;
pub mod cache;
pub mod extract;
pub mod model_cache;
pub mod parts;
pub mod variants;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A JS number: serialised like `JSON.stringify` (integers without `.0`, NaN and infinities as `null`); `number` in
/// the generated TypeScript.
#[derive(Debug, Clone, Copy, PartialEq, specta::Type)]
#[specta(transparent)]
pub struct Num(pub f64);

/// `null` (what NaN and the infinities serialise as) reads back as NaN.
impl<'de> Deserialize<'de> for Num {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Num(Option::<f64>::deserialize(deserializer)?.unwrap_or(f64::NAN)))
    }
}

impl Serialize for Num {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::skills::js_num(&self.0, serializer)
    }
}
