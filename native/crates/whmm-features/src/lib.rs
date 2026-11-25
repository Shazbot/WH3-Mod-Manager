//! Feature builders over the shared input layer (S3a). See `docs/NATIVE.md` ("S3a").
//!
//! * [`input`]: packs sorted like `readPack`, named DB tables (vanilla DB cache or pack parse), pack loc entries.
//! * [`visuals`]: the Visuals tab's unit list (extraction, merge, loc resolution, build, sort).
//! * [`cache`]: the persistent per-pack contribution cache of the unit list.
#![forbid(unsafe_code)]

pub mod cache;
pub mod input;
pub mod visuals;
