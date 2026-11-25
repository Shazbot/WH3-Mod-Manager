//! Technology tree data (S3b-2): the ten tables folded into a [`extract::RawTech`] (vanilla, then the mods from the
//! lowest to the highest priority), the derived model ([`extract::Tech`]), the payloads ([`assemble`]), the save-path
//! queries ([`query`]) and the vanilla core disk cache ([`cache`]).
pub mod assemble;
pub mod cache;
pub mod extract;
pub mod query;

#[cfg(test)]
mod tests;
