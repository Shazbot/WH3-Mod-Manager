//! `visuals/referenceCache.ts`, its per-pack reference files: `headless/visuals/references/<hash>.bin` under the cache
//! folder, in the format of the Node tools (zstd level 1 of one JSON document), and the same name under the app's
//! folder, which is only read. A file is used when it names the identity of the pack as it was opened, the parser
//! revision and the payload limit; anything else, and anything unreadable, is a miss. It is the one disk cache of the
//! Node tools that is worth its place here (docs/HEADLESS.md "Automation caches").
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde::Deserialize;
use serde_json::value::RawValue;

use whmm_platform::file_identity::RawStat;
use whmm_core::sha256::sha256_hex;

use crate::context::{Context, CACHE_CONTENT};
use crate::error::{fs_error, Result};
use crate::object;
use crate::policy::AtomicOutput;
use crate::value::Value;

const VERSION: u32 = 1;
const PARSER_REVISION: &str = "xml-rmv2-texture-slots-v1";
/// Of the file, and of the document in it.
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;

/// What can be kept in a reference file.
pub(crate) trait Record: Sized {
    /// The first part of the record's key.
    const KIND: &'static str;
    fn to_record(&self) -> Value;
    /// `None` for a record that is not one of this kind.
    fn from_record(json: &str) -> Option<Self>;
}

#[derive(Deserialize)]
struct Document {
    version: u32,
    revision: String,
    #[serde(rename = "sourceIdentity")]
    source_identity: String,
    #[serde(rename = "payloadLimit")]
    payload_limit: u64,
    references: HashMap<String, Box<RawValue>>,
}

struct PackRecords {
    identity: String,
    loaded: OnceLock<HashMap<String, Box<RawValue>>>,
    added: Mutex<HashMap<String, String>>,
}

/// The folders of the request, and what it has read from and will add to the files of the packs it looks at.
#[derive(Default)]
pub struct DiskReferences {
    cache_dir: Option<PathBuf>,
    app_dir: Option<PathBuf>,
    packs: Mutex<HashMap<String, Arc<PackRecords>>>,
    unavailable: AtomicBool,
    written: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `identityString`.
fn identity(path: &str, stat: &RawStat) -> String {
    Value::strings([
        path.to_string(),
        stat.size.to_string(),
        stat.mtime_ns.to_string(),
        stat.ctime_ns.to_string(),
        stat.dev.to_string(),
        stat.ino.to_string(),
    ])
    .to_json()
}

fn file_name(pack: &str) -> String {
    format!("{}.bin", sha256_hex(pack.as_bytes()))
}

fn record_key<T: Record>(entry: &str) -> String {
    format!(
        "{}:{}",
        T::KIND,
        whmm_core::js::lower(&entry.replace('\\', "/"))
    )
}

/// `None` for anything that is not a reference file of this pack.
fn read_document(
    context: &Context,
    path: &Path,
    identity: &str,
) -> Option<HashMap<String, Box<RawValue>>> {
    let allowed = context
        .policy
        .assert_read_path(&path.to_string_lossy())
        .ok()?;
    let meta = fs::metadata(&allowed).ok()?;
    if !meta.is_file() || meta.len() > MAX_CACHE_BYTES {
        return None;
    }
    let bytes = fs::read(&allowed).ok()?;
    let text = whmm_core::zstd_codec::decompress_bounded(&bytes, MAX_CACHE_BYTES).ok()?;
    let document: Document = serde_json::from_slice(&text).ok()?;
    let current = document.version == VERSION
        && document.revision == PARSER_REVISION
        && document.source_identity == identity
        && document.payload_limit == context.max_payload_bytes;
    current.then_some(document.references)
}

impl DiskReferences {
    /// `cache_dir` is the root that is written to, `app_dir` the app's folder.
    pub fn new(cache_dir: Option<&str>, app_dir: Option<&str>) -> Self {
        let root = |dir: &str| PathBuf::from(crate::policy::resolve(dir));
        Self {
            cache_dir: cache_dir
                .filter(|dir| !dir.is_empty())
                .map(|dir| root(dir).join("headless")),
            app_dir: app_dir.filter(|dir| !dir.is_empty()).map(root),
            ..Default::default()
        }
    }

    /// Whether a file could not be written, asked once.
    pub fn take_unavailable(&self) -> bool {
        self.unavailable.swap(false, Ordering::Relaxed)
    }

    /// Forgets what an earlier request left.
    pub fn clear(&self) {
        lock(&self.packs).clear();
        self.written.store(0, Ordering::Relaxed);
    }

    fn pack(&self, context: &Context, pack: &str, stat: &RawStat) -> Option<Arc<PackRecords>> {
        context.cache(CACHE_CONTENT)?;
        if self.cache_dir.is_none() && self.app_dir.is_none() {
            return None;
        }
        let records = lock(&self.packs)
            .entry(pack.to_string())
            .or_insert_with(|| {
                Arc::new(PackRecords {
                    identity: identity(pack, stat),
                    loaded: OnceLock::new(),
                    added: Mutex::default(),
                })
            })
            .clone();
        records.loaded.get_or_init(|| {
            [&self.cache_dir, &self.app_dir]
                .into_iter()
                .flatten()
                .find_map(|root| {
                    let path = root
                        .join("visuals")
                        .join("references")
                        .join(file_name(pack));
                    read_document(context, &path, &records.identity)
                })
                .unwrap_or_default()
        });
        Some(records)
    }

    pub(crate) fn get<T: Record>(
        &self,
        context: &Context,
        pack: &str,
        stat: &RawStat,
        entry: &str,
    ) -> Option<T> {
        let records = self.pack(context, pack, stat)?;
        let raw = records.loaded.get()?.get(&record_key::<T>(entry))?;
        T::from_record(raw.get())
    }

    /// Notes a record that was parsed from the pack, to be written when the request ends.
    pub(crate) fn add<T: Record>(
        &self,
        context: &Context,
        pack: &str,
        stat: &RawStat,
        entry: &str,
        value: &T,
    ) {
        if self.cache_dir.is_none() {
            return;
        }
        if let Some(records) = self.pack(context, pack, stat) {
            let json = value.to_record().to_json();
            lock(&records.added).insert(record_key::<T>(entry), json);
        }
    }

    /// Writes the file of a pack that a scan is done with, if it has new records, and lets go of what was held of it.
    pub(crate) fn release(&self, context: &Context, pack: &str) -> Result<()> {
        let records = lock(&self.packs).remove(pack);
        match records {
            Some(records) => self.write_pack(context, pack, &records),
            None => Ok(()),
        }
    }

    /// Writes what is left and returns how many files this request wrote.
    pub fn flush(&self, context: &Context) -> Result<u64> {
        let packs = std::mem::take(&mut *lock(&self.packs));
        for (pack, records) in packs {
            self.write_pack(context, &pack, &records)?;
        }
        Ok(self.written.swap(0, Ordering::Relaxed))
    }

    /// A file that cannot be written never changes a result; a cancellation ends the request.
    fn write_pack(&self, context: &Context, pack: &str, records: &PackRecords) -> Result<()> {
        context.cancel.check()?;
        let added = std::mem::take(&mut *lock(&records.added));
        let Some(root) = self.cache_dir.as_ref().filter(|_| !added.is_empty()) else {
            return Ok(());
        };
        let path = root
            .join("visuals")
            .join("references")
            .join(file_name(pack))
            .to_string_lossy()
            .into_owned();
        let Some(text) = document(context, records, added) else {
            return Ok(());
        };
        match write(context, &path, pack, &text) {
            Ok(()) => {
                self.written.fetch_add(1, Ordering::Relaxed);
            }
            Err(_) => {
                context.cancel.check()?;
                self.unavailable.store(true, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

/// The document of a pack, unless it is larger than a reader would take.
fn document(
    context: &Context,
    records: &PackRecords,
    added: HashMap<String, String>,
) -> Option<String> {
    let header = object!(
        "version" => VERSION,
        "revision" => PARSER_REVISION,
        "sourceIdentity" => &records.identity,
        "payloadLimit" => context.max_payload_bytes,
    )
    .to_json();
    let mut text = header[..header.len() - 1].to_string();
    text.push_str(",\"references\":{");
    let kept = records.loaded.get().into_iter().flatten();
    let mut merged: Vec<(&str, &str)> = kept
        .filter(|(key, _)| !added.contains_key(*key))
        .map(|(key, raw)| (key.as_str(), raw.get()))
        .chain(
            added
                .iter()
                .map(|(key, json)| (key.as_str(), json.as_str())),
        )
        .collect();
    merged.sort_unstable_by_key(|(key, _)| *key);
    for (index, (key, json)) in merged.into_iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&Value::from(key).to_json());
        text.push(':');
        text.push_str(json);
        if text.len() as u64 > MAX_CACHE_BYTES {
            return None;
        }
    }
    text.push_str("}}");
    (text.len() as u64 <= MAX_CACHE_BYTES).then_some(text)
}

fn write(context: &Context, path: &str, pack: &str, text: &str) -> Result<()> {
    context.policy.assert_read_target_path(path)?;
    let allowed = context.policy.assert_write_path(path)?;
    let bytes = whmm_core::zstd_codec::compress(text.as_bytes(), 1)
        .map_err(|message| crate::error::AutomationError::new(crate::Code::Internal, message))?;
    let sources = [pack.to_string()];
    context.policy.with_atomic_output(
        AtomicOutput {
            output_path: &allowed,
            overwrite: true,
            source_paths: &sources,
        },
        Box::new(move |temporary| {
            fs::write(temporary, &bytes)
                .map_err(|e| fs_error(&e, "write", &temporary.to_string_lossy()))
        }),
        None,
    )?;
    Ok(())
}
