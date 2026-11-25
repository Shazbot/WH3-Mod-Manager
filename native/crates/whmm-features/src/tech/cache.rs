//! The vanilla tech core cache (S3b-2): the folded vanilla [`RawTech`] (before any mod) in one zstd-compressed JSON
//! file, a new format (the TypeScript build had no disk cache for tech trees). Valid for the same magic,
//! [`CACHE_VERSION`], game, app version, schema hash and vanilla table packs (resolved path, size, mtime); anything
//! else, or a corrupt file, is a miss. Mods are never part of it, so toggling one keeps it. Written with temp file +
//! rename. Bump [`CACHE_VERSION`] whenever the extraction rules or the shape of `RawTech` change.
use super::extract::RawTech;
use crate::skills::cache::CoreKey;
use serde::{Deserialize, Serialize};
use std::path::Path;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-TECH-CORE";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;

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
    core: &'a RawTech,
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(flatten)]
    header: Header,
    core: RawTech,
}

/// The cached vanilla core, if the file exists and matches `key`.
pub fn load(path: &str, key: &CoreKey) -> Option<RawTech> {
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
pub fn save(path: &str, key: &CoreKey, core: &RawTech) -> Result<(), String> {
    let out = FileOut { header: Header { magic: CACHE_MAGIC.to_string(), version: CACHE_VERSION, key: key.clone() }, core };
    let json = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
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
    use crate::cache::PackIdentity;
    use crate::skills::ordmap::OrdMap;

    fn key() -> CoreKey {
        CoreKey::new("wh3", "1.0.0", "abcd", &[PackIdentity { key: "k:\\db.pack".into(), size: 10, mtime_ms: 5.5 }])
    }

    #[test]
    fn a_core_round_trips_and_a_changed_key_is_a_miss() {
        let mut core = RawTech::default();
        core.sets.upsert("s", vec![("key".into(), "s".into()), ("localised_name".into(), "Set".into())]);
        let mut inner = OrdMap::new();
        inner.upsert("e", vec![("technology".into(), "t".into())]);
        core.tech_effects.upsert("t", inner);
        core.effects.upsert("e", None);
        core.effect_scopes.upsert("e", "faction_to_faction_own".into());
        let dir = std::env::temp_dir().join(format!("whmm-tech-core-{}", std::process::id()));
        let path = dir.join("core.bin").to_string_lossy().into_owned();
        save(&path, &key(), &core).unwrap();
        let back = load(&path, &key()).expect("hit");
        assert_eq!(back.sets.get("s").unwrap()[1].1, "Set");
        assert_eq!(back.tech_effects.get("t").unwrap().get("e").unwrap()[0].1, "t");
        assert_eq!(back.effects.get("e"), Some(&None));
        assert_eq!(back.effect_scopes.get("e").map(String::as_str), Some("faction_to_faction_own"));
        let mut stale = key();
        stale.packs[0].mtime_ms = 6.0;
        assert!(load(&path, &stale).is_none());
        let mut other = key();
        other.schema_hash = "x".into();
        assert!(load(&path, &other).is_none());
        std::fs::write(&path, b"garbage").unwrap();
        assert!(load(&path, &key()).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
