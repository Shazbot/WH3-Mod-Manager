//! The per-request store: the environment's packs, and what has been decoded from their files. Everything here is a
//! pure function of the packs, so it is shared between threads and between the operations of a request; what a
//! request has found out on the way (diagnostics, completeness) is in [`super::rows::Session`]. The cross-request
//! caches of the Node cache service belong behind this type.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use whmm_core::db::DbVersion;
use whmm_core::rmv2::{
    material_name, parse_rmv2, parse_rmv2_texture_metadata, MetadataError, MetadataLimits,
    ParseOptions, RangeSource, Rmv2Error, Texture,
};

use super::files::FilePool;
use super::xml::Extraction;
use super::{Candidate, Environment, Provider};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::pack_access::ClosedPack;
use crate::tables::{load_packed_table, table_rows, version_extra, VersionExtra};
use crate::value::Value;

/// A decoded DB or loc table with its rows as JSON values in schema field order.
pub struct TableData {
    pub is_loc: bool,
    pub version: DbVersion,
    pub extra: VersionExtra,
    pub rows: Vec<Vec<Value>>,
}

impl TableData {
    pub fn column(&self, name: &str) -> Option<usize> {
        self.version
            .fields
            .iter()
            .position(|field| field.name == name)
    }
}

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

impl ModelMeta {
    pub fn parts(&self) -> impl Iterator<Item = &ModelPart> {
        self.lods.iter().flat_map(|(_, parts)| parts)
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
        load: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<Arc<T>, E> {
        let slot = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(key)
            .or_default()
            .clone();
        slot.get_or_init(|| load().map(Arc::new)).clone()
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
        let bytes = self
            .env
            .files
            .payload(self.context, pack, candidate.entry as usize)?;
        pack.check_unchanged(changed)?;
        Ok(bytes)
    }

    /// `readAutomationReadonlyTable`.
    pub fn table(&self, candidate: Candidate) -> Result<Arc<TableData>> {
        self.caches
            .tables
            .get(self.file_key(candidate), || self.read_table(candidate))
    }

    /// The same without keeping it, for a caller that has its own use for the rows.
    pub fn read_table(&self, candidate: Candidate) -> Result<TableData> {
        // The cache service lets a payload that cannot be read through as an unexpected error.
        let payload = self.payload(candidate).map_err(|error| {
            match self.context.use_cache && error.code != Code::Cancelled {
                true => AutomationError::new(Code::Internal, error.message),
                false => error,
            }
        })?;
        let loaded = load_packed_table(self.entry_name(candidate), &payload)?;
        let rows = table_rows(&loaded)?;
        let extra = match loaded.is_loc {
            true => VersionExtra::default(),
            false => version_extra(&loaded.table, loaded.version.version),
        };
        Ok(TableData {
            is_loc: loaded.is_loc,
            version: loaded.version,
            extra,
            rows,
        })
    }

    /// The references of an XML-backed asset.
    pub fn extraction(&self, candidate: Candidate) -> Result<Arc<Extraction>> {
        self.caches
            .xml
            .get(self.file_key(candidate), || self.read_extraction(candidate))
    }

    /// The same without keeping it, for scans that would otherwise retain every file.
    pub fn read_extraction(&self, candidate: Candidate) -> Result<Extraction> {
        Ok(super::xml::extract(&decode_text(&self.payload(candidate)?)))
    }

    /// An extraction for a scan of every asset.
    pub fn scan_extraction(&self, candidate: Candidate) -> Result<Arc<Extraction>> {
        match self.retain_scans {
            true => self.extraction(candidate),
            false => self.read_extraction(candidate).map(Arc::new),
        }
    }

    /// A model for a scan of every asset.
    pub fn scan_model(
        &self,
        candidate: Candidate,
    ) -> std::result::Result<Arc<ModelMeta>, ModelError> {
        match self.retain_scans {
            true => self.model(candidate),
            false => self.read_model(candidate).map(Arc::new),
        }
    }

    pub fn model(&self, candidate: Candidate) -> std::result::Result<Arc<ModelMeta>, ModelError> {
        self.caches
            .models
            .get(self.file_key(candidate), || self.read_model(candidate))
    }

    pub fn read_model(&self, candidate: Candidate) -> std::result::Result<ModelMeta, ModelError> {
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
        let bytes = self.payload(candidate).map_err(ModelError::Other)?;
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
