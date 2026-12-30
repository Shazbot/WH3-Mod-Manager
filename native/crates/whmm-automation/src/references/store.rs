//! The per-request store: the environment's packs, and what has been decoded from their files. Everything here is a
//! pure function of the packs, so it is shared between threads and between the operations of a request; what a
//! request has found out on the way (diagnostics, completeness) is in [`super::rows::Session`]. The cross-request
//! caches of the Node cache service belong behind this type.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use serde::Deserialize;

use whmm_core::rmv2::{
    material_name, parse_rmv2, parse_rmv2_texture_metadata, texture_name, MetadataError,
    MetadataLimits, ParseOptions, RangeSource, Rmv2Error, Texture,
};

use super::disk::Record;
use super::files::FilePool;
use super::xml::Extraction;
use super::{Candidate, Environment, Provider};
use crate::cache::{Key, Kind, MemoryCache};
use crate::context::{Context, CACHE_CONTENT};
use crate::error::{AutomationError, Code, Result};
use crate::object;
use crate::pack_access::ClosedPack;
pub use crate::tables::TableData;
use crate::tables::{cached_table, decode_table_for_game};
use crate::value::Value;

pub struct ModelPart {
    pub lod_index: usize,
    pub part_index: usize,
    /// Why the part's layout is not supported; none for a complete part.
    pub unsupported_reason: Option<String>,
    pub material_type_id: u16,
    pub textures: Option<Vec<Texture>>,
}

impl ModelPart {
    pub fn material_type_name(&self) -> &'static str {
        material_name(self.material_type_id).unwrap_or("unknown")
    }
}

/// The texture-only summary of an RMV2 model: the parts of each LOD.
pub struct ModelMeta {
    pub lods: Vec<(usize, Vec<ModelPart>)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextureRecord {
    type_id: Option<i32>,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PartRecord {
    lod_index: usize,
    part_index: usize,
    unsupported_reason: Option<String>,
    material_type_id: u16,
    textures: Option<Vec<TextureRecord>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LodRecord {
    lod_index: usize,
    parts: Vec<PartRecord>,
}

#[derive(Deserialize)]
struct ModelRecord {
    lods: Vec<LodRecord>,
}

/// The type of the terrain texture path, which has no id.
const TERRAIN_TEXTURE: &str = "TerrainTexturePath";

impl Record for ModelMeta {
    const KIND: &'static str = "rmv2";

    /// `CachedRmv2ReferenceModel`.
    fn to_record(&self) -> Value {
        let texture = |texture: &Texture| {
            object!(
                "typeId" => texture.type_id.map_or(Value::Null, Value::from),
                "typeName" => texture.type_name.map_or(Value::Null, Value::from),
                "path" => &texture.path,
                "legacy" => texture.legacy(),
                "source" => texture.source(),
            )
        };
        let part = |part: &ModelPart| {
            let mut value = object!(
                "lodIndex" => part.lod_index,
                "partIndex" => part.part_index,
                "complete" => part.unsupported_reason.is_none(),
            );
            if let Some(reason) = part.unsupported_reason.as_ref().filter(|r| !r.is_empty()) {
                value.set("unsupportedReason", reason);
            }
            value.set("materialTypeId", u32::from(part.material_type_id));
            value.set("materialTypeName", part.material_type_name());
            if let Some(textures) = &part.textures {
                value.set("textures", textures.iter().map(texture).collect::<Vec<_>>());
            }
            value
        };
        let lods = self.lods.iter().map(|(lod, parts)| {
            object!("lodIndex" => *lod, "parts" => parts.iter().map(part).collect::<Vec<_>>())
        });
        object!("lods" => lods.collect::<Vec<_>>())
    }

    fn from_record(json: &str) -> Option<Self> {
        let record: ModelRecord = serde_json::from_str(json).ok()?;
        let texture = |texture: TextureRecord| Texture {
            type_id: texture.type_id,
            type_name: match texture.type_id {
                Some(id) => texture_name(id),
                None => Some(TERRAIN_TEXTURE),
            },
            path: texture.path,
        };
        let part = |part: PartRecord| ModelPart {
            lod_index: part.lod_index,
            part_index: part.part_index,
            unsupported_reason: part.unsupported_reason,
            material_type_id: part.material_type_id,
            textures: part
                .textures
                .map(|textures| textures.into_iter().map(texture).collect()),
        };
        let lods = record
            .lods
            .into_iter()
            .map(|lod| (lod.lod_index, lod.parts.into_iter().map(part).collect()));
        Some(ModelMeta {
            lods: lods.collect(),
        })
    }
}

impl ModelMeta {
    pub fn parts(&self) -> impl Iterator<Item = &ModelPart> {
        self.lods.iter().flat_map(|(_, parts)| parts)
    }

    /// A conservative size in memory.
    fn bytes(&self) -> u64 {
        let parts: usize = self
            .parts()
            .map(|part| {
                let textures: usize = part
                    .textures
                    .iter()
                    .flatten()
                    .map(|texture| std::mem::size_of::<Texture>() + texture.path.len() + 16)
                    .sum();
                let reason = part.unsupported_reason.as_ref().map_or(0, String::len);
                std::mem::size_of::<ModelPart>() + reason + textures + 32
            })
            .sum();
        (64 + self.lods.len() * 48 + parts) as u64
    }
}

/// Why a model could not be read: the codec's refusal, or another failure.
#[derive(Debug, Clone)]
pub enum ModelError {
    Codec(Rmv2Error),
    Other(AutomationError),
}

type Slot<T, E> = Arc<OnceLock<std::result::Result<Arc<T>, E>>>;

/// A file of an open pack: the pack's address and the entry. The pack outlives the caches that name it.
type FileKey = (usize, u32);

/// Values computed once per file, whichever thread asks first.
struct Cache<T, E>(Mutex<HashMap<FileKey, Slot<T, E>>>);

impl<T, E> Default for Cache<T, E> {
    fn default() -> Self {
        Self(Default::default())
    }
}

impl<T, E: Clone> Cache<T, E> {
    fn new() -> Self {
        Self(Mutex::new(HashMap::new()))
    }

    fn get(
        &self,
        key: FileKey,
        load: impl FnOnce() -> std::result::Result<Arc<T>, E>,
    ) -> std::result::Result<Arc<T>, E> {
        let slot = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(key)
            .or_default()
            .clone();
        slot.get_or_init(load).clone()
    }
}

struct Caches {
    tables: Cache<TableData, AutomationError>,
    xml: Cache<Extraction, AutomationError>,
    models: Cache<ModelMeta, ModelError>,
}

/// After a scan of the game the caches hold millions of allocations, and freeing them takes over a second: that happens
/// on its own thread, so that a result, or a cancellation, is not held up by it.
impl Drop for Caches {
    fn drop(&mut self) {
        let caches = (
            std::mem::take(&mut self.tables),
            std::mem::take(&mut self.xml),
            std::mem::take(&mut self.models),
        );
        // Without a thread the caches are freed here, when the closure is dropped.
        let _ = std::thread::Builder::new().spawn(move || drop(caches));
    }
}

pub struct Store<'a> {
    pub context: &'a Context,
    pub env: Environment,
    caches: Arc<Caches>,
    /// Keep what the incoming-reference scan reads: another environment of the request scans the same packs.
    pub retain_scans: bool,
    /// The packs of every store sharing the caches, which keeps their addresses from being reused.
    _shared: Vec<Arc<ClosedPack>>,
}

/// Errors that end a request instead of becoming a diagnostic about one file.
pub fn is_fatal(error: &AutomationError) -> bool {
    matches!(
        error.code,
        Code::Cancelled | Code::Conflict | Code::IoAccess
    )
}

/// `decodePackedTextBuffer`: UTF-16LE with its byte order mark, else UTF-8.
pub fn decode_text(bytes: &[u8]) -> String {
    match bytes.strip_prefix(&[0xff, 0xfe]) {
        Some(rest) => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&pair| u16::from_le_bytes(pair))
                .collect();
            String::from_utf16_lossy(&units)
        }
        None => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// An uncompressed model, read in the ranges the codec asks for.
struct Ranges<'a> {
    files: &'a FilePool,
    provider: &'a Provider,
    entry: usize,
}

impl RangeSource for Ranges<'_> {
    type Error = AutomationError;

    fn len(&self) -> u64 {
        u64::from(self.provider.pack.index().entries[self.entry].file_size)
    }

    fn read(&mut self, offset: u64, length: usize) -> Result<Vec<u8>> {
        self.files
            .range(&self.provider.pack, self.entry, offset, length)
    }
}

impl<'a> Store<'a> {
    pub fn new(context: &'a Context, env: Environment) -> Self {
        Self {
            context,
            env,
            caches: Arc::new(Caches {
                tables: Cache::new(),
                xml: Cache::new(),
                models: Cache::new(),
            }),
            retain_scans: false,
            _shared: Vec::new(),
        }
    }

    /// A store over another load order that shares what was decoded from the packs both have; `env` must have been
    /// prepared with `reuse` set to the other store's environment.
    pub fn sharing(env: Environment, other: &Store<'a>) -> Self {
        let _shared = other
            .env
            .providers
            .iter()
            .map(|provider| provider.pack.clone())
            .chain(other._shared.iter().cloned())
            .collect();
        Self {
            context: other.context,
            env,
            caches: other.caches.clone(),
            retain_scans: other.retain_scans,
            _shared,
        }
    }

    fn file_key(&self, candidate: Candidate) -> FileKey {
        let pack = Arc::as_ptr(&self.provider(candidate).pack);
        (pack as usize, candidate.entry)
    }

    pub fn provider(&self, candidate: Candidate) -> &Provider {
        &self.env.providers[candidate.provider as usize]
    }

    pub fn pack_path(&self, candidate: Candidate) -> &str {
        self.provider(candidate).pack.path()
    }

    pub fn kind(&self, candidate: Candidate) -> &'static str {
        self.provider(candidate).kind.as_str()
    }

    pub fn entry_name(&self, candidate: Candidate) -> &str {
        &self.provider(candidate).pack.index().entries[candidate.entry as usize].name
    }

    /// `readAutomationPayload`: the entry's bytes, from a pack that has not changed.
    pub fn payload(&self, candidate: Candidate) -> Result<Vec<u8>> {
        let pack = &self.provider(candidate).pack;
        let changed = "Pack changed since its index was read";
        pack.check_unchanged(changed)?;
        let bytes = self.unchecked_payload(candidate)?;
        pack.check_unchanged(changed)?;
        Ok(bytes)
    }

    /// The bytes alone, for a scan over every asset: two looks at the file for each of them cost as much as the rest
    /// of the scan, so the pack is checked once when the request ends.
    fn unchecked_payload(&self, candidate: Candidate) -> Result<Vec<u8>> {
        let pack = &self.provider(candidate).pack;
        self.env
            .files
            .payload(self.context, pack, candidate.entry as usize)
    }

    /// `readAutomationReadonlyTable`.
    pub fn table(&self, candidate: Candidate) -> Result<Arc<TableData>> {
        self.caches.tables.get(self.file_key(candidate), || {
            let pack = &self.provider(candidate).pack;
            cached_table(
                self.context,
                pack.path(),
                pack.identity(),
                candidate.entry as usize,
                self.entry_name(candidate),
                || self.table_payload(candidate),
            )
        })
    }

    /// The same without keeping it, for a caller that has its own use for the rows.
    pub fn read_table(&self, candidate: Candidate) -> Result<TableData> {
        decode_table_for_game(self.context.pack_game, self.entry_name(candidate), &self.table_payload(candidate)?)
    }

    fn table_payload(&self, candidate: Candidate) -> Result<Vec<u8>> {
        // The cache service lets a payload that cannot be read through as an unexpected error.
        self.payload(candidate).map_err(|error| {
            match self.context.use_cache && error.code != Code::Cancelled {
                true => AutomationError::new(Code::Internal, error.message),
                false => error,
            }
        })
    }

    /// A value from the memory cache, or loaded and then kept there. `scan` marks what a request would not hold on to
    /// itself. Only what `load` returns without an error is kept, under the identity the pack was opened with, and the
    /// request fails at its end if the pack has changed meanwhile.
    fn remembered<T: Record + Send + Sync + 'static, E>(
        &self,
        candidate: Candidate,
        kind: Kind,
        scan: bool,
        bytes: impl FnOnce(&T) -> u64,
        load: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<Arc<T>, E> {
        let pack = &self.provider(candidate).pack;
        if let Some(stat) = pack.identity() {
            self.context.check_later(pack.path(), stat);
        }
        let cache: Option<&MemoryCache> = self.context.cache(CACHE_CONTENT);
        let Some((cache, stat)) = cache.zip(pack.identity()) else {
            return load().map(Arc::new);
        };
        let key = Key::new(
            pack.path(),
            stat,
            kind,
            candidate.entry,
            self.context.max_payload_bytes,
        );
        if !self.context.cancel.is_cancelled() {
            if let Some(value) = cache.get::<T>(&key) {
                return Ok(value);
            }
        }
        // Then the file of the pack on disk.
        let disk = &self.context.disk;
        let name = self.entry_name(candidate);
        let value = match disk.get::<T>(self.context, pack.path(), stat, name) {
            Some(value) => {
                cache.count_disk_hit();
                Arc::new(value)
            }
            None => {
                let value = Arc::new(load()?);
                disk.add(self.context, pack.path(), stat, name, &*value);
                value
            }
        };
        if !scan {
            cache.insert(key, value.clone(), bytes(&value));
        } else if cache.keeps_scans() {
            cache.insert_if_room(key, value.clone(), bytes(&value));
        }
        Ok(value)
    }

    /// The references of an XML-backed asset.
    pub fn extraction(&self, candidate: Candidate) -> Result<Arc<Extraction>> {
        self.caches.xml.get(self.file_key(candidate), || {
            self.read_extraction(candidate, false)
        })
    }

    fn read_extraction(&self, candidate: Candidate, scan: bool) -> Result<Arc<Extraction>> {
        self.remembered(candidate, Kind::Extraction, scan, Extraction::bytes, || {
            let bytes = match scan {
                true => self.unchecked_payload(candidate),
                false => self.payload(candidate),
            }?;
            Ok(super::xml::extract(&decode_text(&bytes)))
        })
    }

    /// An extraction for a scan of every asset.
    pub fn scan_extraction(&self, candidate: Candidate) -> Result<Arc<Extraction>> {
        match self.retain_scans {
            true => self.caches.xml.get(self.file_key(candidate), || {
                self.read_extraction(candidate, true)
            }),
            false => self.read_extraction(candidate, true),
        }
    }

    /// A scan has read all it will of this pack: its reference file is written, unless the pack has changed, which
    /// ends the request anyway.
    pub fn release_references(&self, provider: u32) -> Result<()> {
        let pack = &self.env.providers[provider as usize].pack;
        if pack.check_unchanged("").is_err() {
            return Ok(());
        }
        self.context.disk.release(self.context, pack.path())
    }

    /// A model for a scan of every asset.
    pub fn scan_model(
        &self,
        candidate: Candidate,
    ) -> std::result::Result<Arc<ModelMeta>, ModelError> {
        match self.retain_scans {
            true => self.caches.models.get(self.file_key(candidate), || {
                self.read_model(candidate, true)
            }),
            false => self.read_model(candidate, true),
        }
    }

    pub fn model(&self, candidate: Candidate) -> std::result::Result<Arc<ModelMeta>, ModelError> {
        self.caches.models.get(self.file_key(candidate), || {
            self.read_model(candidate, false)
        })
    }

    fn read_model(
        &self,
        candidate: Candidate,
        scan: bool,
    ) -> std::result::Result<Arc<ModelMeta>, ModelError> {
        self.remembered(candidate, Kind::Model, scan, ModelMeta::bytes, || {
            self.parse_model(candidate, scan)
        })
    }

    fn parse_model(
        &self,
        candidate: Candidate,
        scan: bool,
    ) -> std::result::Result<ModelMeta, ModelError> {
        let provider = self.provider(candidate);
        let entry = candidate.entry as usize;
        let packed = &provider.pack.index().entries[entry];
        self.context.cancel.check().map_err(ModelError::Other)?;
        if !packed.is_compressed {
            let limit = self.context.max_payload_bytes;
            if u64::from(packed.file_size) > limit {
                return Err(ModelError::Other(AutomationError::new(
                    Code::Validation,
                    format!(
                        "Stored payload {} exceeds configured {limit} byte limit",
                        packed.name
                    ),
                )));
            }
            let mut source = Ranges {
                files: &self.env.files,
                provider,
                entry,
            };
            let model = parse_rmv2_texture_metadata(&mut source, MetadataLimits::default())
                .map_err(|error| match error {
                    MetadataError::Model(error) => ModelError::Codec(error),
                    MetadataError::Source(error) => ModelError::Other(error),
                })?;
            let lods = model.lods.into_iter().enumerate().map(|(lod, parts)| {
                let parts = parts.into_iter().map(|part| ModelPart {
                    lod_index: part.lod_index,
                    part_index: part.part_index,
                    unsupported_reason: part.unsupported_reason,
                    material_type_id: part.material_type_id,
                    textures: part.textures,
                });
                (lod, parts.collect())
            });
            return Ok(ModelMeta {
                lods: lods.collect(),
            });
        }
        let bytes = match scan {
            true => self.unchecked_payload(candidate),
            false => self.payload(candidate),
        }
        .map_err(ModelError::Other)?;
        let options = ParseOptions {
            texture_slots_only: true,
        };
        let model = parse_rmv2(&bytes, options).map_err(ModelError::Codec)?;
        let lods = model.lods.into_iter().map(|lod| {
            let parts = lod.parts.into_iter().map(|part| ModelPart {
                lod_index: part.lod_index,
                part_index: part.part_index,
                unsupported_reason: part.unsupported_reason,
                material_type_id: part.material_type_id,
                textures: part.textures,
            });
            (lod.lod_index, parts.collect())
        });
        Ok(ModelMeta {
            lods: lods.collect(),
        })
    }
}
