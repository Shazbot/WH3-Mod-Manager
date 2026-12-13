//! ESF (Total War campaign save/startpos) codec and the Mixer faction-removal edit.
//!
//! Pure Rust port of `tools/esf/src/{esf,edit}`: the CAAB/CBAB reader, the editable record tree, the writer, the
//! LZMA wrapper and `removeFactionsFromStartpos`. Output is byte-identical to the TypeScript implementation, and
//! every error message equals the TypeScript text. No napi, no unsafe code.

#![forbid(unsafe_code)]

pub mod caab;
pub mod cancel;
pub mod campaign_save;
pub mod campaign_state;
pub mod compressed;
pub mod edit;
pub mod error;
pub mod js;
pub mod map_extract;
pub mod recompress;
pub mod roundtrip;
pub mod scalar;
pub mod tree;
pub mod writer;

pub use error::{EsfError, Result};

#[cfg(test)]
mod campaign_tests;
#[cfg(test)]
mod cancel_tests;
#[cfg(test)]
mod tests;
