use serde::Deserialize;
use specta::Type;

use crate::backend::Backend;

#[derive(Debug, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    #[specta(type = f64)]
    pub wvfc_generation: u64,
    pub game: String,
    pub user_data_units: Vec<u16>,
}

impl SessionInput {
    /// Samples volatile scheduler values from Rust-owned app state at session open.
    pub fn from_backend(backend: &Backend) -> Result<Self, crate::error::CommandError> {
        let game = backend.app().current_game_name();
        let user_data = backend.app().user_data_dir().unwrap_or_default();
        let cache = std::path::Path::new(&user_data).join("vanilla-pack-files-cache.bin");
        let wvfc_generation = std::fs::metadata(cache)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |duration| duration.as_nanos().min(u128::from(u64::MAX)) as u64);
        Ok(Self {
            wvfc_generation,
            game,
            user_data_units: user_data.encode_utf16().collect(),
        })
    }
}
