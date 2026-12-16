//! The icon registry behind the `whmm://icon/<generation>/<path>` host (`registerIconAssets`, `clearIconAssets`).
//!
//! Skills, Technology, the Unit Viewer, Buildings and Ancillaries register the icon bytes they read out of the packs;
//! pack paths are unique across the game and a mod overriding an icon overrides it for all of them, so the last write
//! wins. The generation is a cache buster owned by the caller of `register`: URLs carry it, the lookup ignores it, so a
//! view holding an older generation still gets the current bytes. The registry sits beside the app state's lock, not in
//! it: serving an icon never takes the state lock.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

use whmm_features::asset_url::normalize_asset_path;

/// One registered icon.
#[derive(Debug)]
pub struct IconEntry {
    pub bytes: Arc<[u8]>,
    pub mime: String,
}

#[derive(Default)]
pub(crate) struct IconRegistry {
    entries: RwLock<HashMap<String, Arc<IconEntry>>>,
    generation: AtomicU32,
}

impl IconRegistry {
    /// Adds the icons (key: the normalised path, last write wins) and returns the new generation (bumped after the insert).
    pub(crate) fn register(&self, icons: impl IntoIterator<Item = (String, Vec<u8>, String)>) -> u32 {
        {
            let mut entries = self.entries.write().unwrap_or_else(|poisoned| poisoned.into_inner());
            for (path, bytes, mime) in icons {
                entries.insert(normalize_asset_path(&path), Arc::new(IconEntry { bytes: bytes.into(), mime }));
            }
        }
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Drops every icon (a game switch) and bumps the generation. Returns the new generation.
    pub(crate) fn clear(&self) -> u32 {
        self.entries.write().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// The icon of a path in any spelling.
    pub(crate) fn get(&self, path: &str) -> Option<Arc<IconEntry>> {
        self.entries.read().unwrap_or_else(|poisoned| poisoned.into_inner()).get(&normalize_asset_path(path)).cloned()
    }

    pub(crate) fn generation(&self) -> u32 {
        self.generation.load(Ordering::SeqCst)
    }
}
