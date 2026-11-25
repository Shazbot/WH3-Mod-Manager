//! The vanilla skills core cache (S3b-1): the folded vanilla [`RawCore`] (core and ability tables) in one
//! zstd-compressed JSON file, a new format (the TypeScript `vanilla-skills-data-core-cache.bin` is not read).
//! Valid for the same magic, [`CACHE_VERSION`], game, app version, schema hash and `db.pack` (resolved path, size,
//! mtime, plus any other vanilla pack the tables came from); anything else, or a corrupt file, is a miss. Mods are never part of it, so toggling one keeps it. Non
//! finite numbers (a `NaN` level from a broken table) are stored losslessly. Written with temp file + rename.
//!
//! Bump [`CACHE_VERSION`] whenever the extraction rules or the shape of `RawCore` change.
use super::extract::RawCore;
use crate::cache::PackIdentity;
use serde::{Deserialize, Serialize};
use std::path::Path;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-SKILLS-CORE";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;

/// What the cached core was built from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreKey {
    pub game: String,
    pub app_version: String,
    pub schema_hash: String,
    /// Every vanilla pack the tables were read from, in order (`db.pack` alone for the shipped games).
    pub packs: Vec<PackStamp>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackStamp {
    pub key: String,
    pub size: u64,
    pub mtime_ms: f64,
}

impl CoreKey {
    pub fn new(game: &str, app_version: &str, schema_hash: &str, packs: &[PackIdentity]) -> CoreKey {
        CoreKey {
            game: game.to_string(),
            app_version: app_version.to_string(),
            schema_hash: schema_hash.to_string(),
            packs: packs
                .iter()
                .map(|p| PackStamp { key: p.key.clone(), size: p.size, mtime_ms: p.mtime_ms })
                .collect(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    magic: String,
    version: u32,
    key: CoreKey,
}

#[derive(Serialize)]
struct FileOut<'a> {
    #[serde(flatten)]
    header: Header,
    core: &'a RawCore,
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(flatten)]
    header: Header,
    core: RawCore,
}

/// The cached vanilla core, if the file exists and matches `key`.
pub fn load(path: &str, key: &CoreKey) -> Option<RawCore> {
    let bytes = std::fs::read(path).ok()?;
    let json = zstd_codec::decompress(&bytes).ok()?;
    let file: FileIn = serde_json::from_slice(&json).ok()?;
    if file.header.magic != CACHE_MAGIC || file.header.version != CACHE_VERSION || file.header.key != *key {
        return None;
    }
    let mut core = file.core;
    core.reindex();
    Some(core)
}

/// Writes the cache (temp file + rename).
pub fn save(path: &str, key: &CoreKey, core: &RawCore) -> Result<(), String> {
    let out = FileOut {
        header: Header { magic: CACHE_MAGIC.to_string(), version: CACHE_VERSION, key: key.clone() },
        core,
    };
    let json = super::with_lossless(|| serde_json::to_vec(&out)).map_err(|e| e.to_string())?;
    let packed = zstd_codec::compress(&json, ZSTD_LEVEL)?;
    let target = Path::new(path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    static NEXT_TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = format!("{path}.tmp-{}-{}", std::process::id(), NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let written = std::fs::write(&tmp, &packed).and_then(|()| std::fs::rename(&tmp, target));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::extract::{EffectRow, SkillRow};

    fn key() -> CoreKey {
        CoreKey::new("wh3", "1.0.0", "abcd", &[PackIdentity { key: "k:\\db.pack".into(), size: 10, mtime_ms: 5.5 }])
    }

    #[test]
    fn a_core_with_nan_and_infinite_numbers_round_trips() {
        let mut core = RawCore::default();
        core.skills.upsert("s", SkillRow { key: "s".into(), icon_path: "i".into(), max_level: f64::NAN, unlock_rank: f64::INFINITY });
        core.skill_effects.upsert(
            "s\0e\0NaN\00",
            EffectRow { key: "s".into(), effect_scope: "x".into(), level: f64::NAN, value: "1".into(), effect_key: "e".into() },
        );
        core.locks.upsert("n", vec![("s".into(), crate::skills::LossyF64(f64::NEG_INFINITY)), ("t".into(), crate::skills::LossyF64(2.5))]);
        core.abilities.kv_direct_damage_large = 0.9;
        core.abilities.ui_unit_stat_icons_by_stat.upsert("a", "b".into());
        let dir = std::env::temp_dir().join(format!("whmm-skills-core-{}", std::process::id()));
        let path = dir.join("core.bin").to_string_lossy().into_owned();
        save(&path, &key(), &core).unwrap();
        let back = load(&path, &key()).expect("hit");
        let skill = back.skills.get("s").unwrap();
        assert!(skill.max_level.is_nan());
        assert_eq!(skill.unlock_rank, f64::INFINITY);
        assert!(back.skill_effects.values().next().unwrap().level.is_nan());
        assert_eq!(back.locks.get("n").unwrap()[0].1 .0, f64::NEG_INFINITY);
        assert_eq!(back.locks.get("n").unwrap()[1].1 .0, 2.5);
        assert_eq!(back.abilities.kv_direct_damage_large, 0.9);
        assert_eq!(back.abilities.ui_unit_stat_icons_by_stat.get("a").map(String::as_str), Some("b"));
        // a stale key is a miss
        let mut stale = key();
        stale.packs[0].size = 11;
        assert!(load(&path, &stale).is_none());
        let mut other_app = key();
        other_app.app_version = "2".into();
        assert!(load(&path, &other_app).is_none());
        assert!(load(&dir.join("missing").to_string_lossy(), &key()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
