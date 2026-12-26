//! Feature builders over the shared input layer (S3a, S3b).
//!
//! * [`input`]: packs sorted like `readPack`, named DB tables (vanilla DB cache or pack parse), pack loc entries.
//! * [`visuals`]: the Visuals tab's unit list (extraction, merge, loc resolution, build, sort).
//! * [`cache`]: the persistent per-pack contribution cache of the unit list.
//! * [`low_detail`]: low-detail copies of the game's textures and models (the launch option).
//! * [`loc`], [`effects`]: shared loc chain (mods over vanilla) and effect text helpers.
#![forbid(unsafe_code)]

pub mod ancillaries;
pub mod asset_url;
pub mod buildings;
pub mod cache;
pub mod effects;
pub mod esf_map;
pub mod icons;
pub mod input;
pub mod loc;
pub mod low_detail;
pub mod skills;
pub mod tech;
pub mod unit_viewer;
pub mod visuals;
