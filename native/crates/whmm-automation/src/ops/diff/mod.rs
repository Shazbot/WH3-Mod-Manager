//! `pack_diff` of `diff.ts`: the files of two packs compared by content, what changed inside the ones that can be read,
//! and on request the units that use the changes.
mod affected;
mod dds;
mod delta;
mod rmv2;
mod semantic;
mod summary;

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;

use whmm_core::collation;
use whmm_core::json::JsonObject;
use whmm_core::pack::PackEntry;
use whmm_core::sha256::sha256_hex;

use super::{count, flag, optional_text, publish, strings, text, Outcome};
use crate::context::{Context, Progress};
use crate::error::{AutomationError, Code, Result};
use crate::glob::Glob;
use crate::object;
use crate::pack_access::{open_pack, Pack};
use crate::policy::pack_file_path_key;
use crate::value::Value;

const CHANGED: &str = "Pack changed since its index was read";
/// Entries compared together, and between two progress lines.
const CHUNK: usize = 128;

fn progress(context: &Context, stage: &str, completed: usize, total: usize, message: String) {
    if let Some(progress) = &context.progress {
        progress(&Progress {
            stage: stage.into(),
            completed: Some(completed as u64),
            total: Some(total as u64),
            paths: (stage != "reading").then_some(total as u64),
            message: Some(message),
            ..Default::default()
        });
    }
}

/// An entry of one side, with its content hash when something needs it.
#[derive(Clone)]
struct Side {
    entry: usize,
    /// Empty when nothing asks for it.
    sha256: String,
    logical_size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Added,
    Removed,
    Changed,
    Identical,
    Moved,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Removed => "removed",
            Status::Changed => "changed",
            Status::Identical => "identical",
            Status::Moved => "moved",
        }
    }
}

struct Record {
    before: Option<Side>,
    after: Option<Side>,
    status: Status,
    /// The removed path a moved file had.
    from: Option<String>,
    ambiguous: bool,
    suppressed: bool,
}

struct Packs {
    before: Pack,
    after: Pack,
}

impl Record {
    fn before_entry<'p>(&self, packs: &'p Packs) -> Option<&'p PackEntry> {
        self.before
            .as_ref()
            .map(|side| packs.before.entry(side.entry))
    }
    fn after_entry<'p>(&self, packs: &'p Packs) -> Option<&'p PackEntry> {
        self.after
            .as_ref()
            .map(|side| packs.after.entry(side.entry))
    }
    fn name<'p>(&self, packs: &'p Packs) -> &'p str {
        self.after_entry(packs)
            .or_else(|| self.before_entry(packs))
            .map_or("", |entry| &entry.name)
    }
}

/// `indexByCanonicalPath`.
fn index_by_path(pack: &Pack) -> Result<(Vec<String>, HashMap<String, usize>)> {
    let mut keys = Vec::with_capacity(pack.index().entries.len());
    let mut entries = HashMap::with_capacity(pack.index().entries.len());
    for (position, entry) in pack.index().entries.iter().enumerate() {
        let key = pack_file_path_key(&entry.name);
        if entries.insert(key.clone(), position).is_some() {
            return Err(AutomationError::with(
                Code::Conflict,
                format!(
                    "Pack contains duplicate normalized file path: {}",
                    entry.name
                ),
                object!("packPath" => pack.path(), "key" => key),
            ));
        }
        keys.push(key);
    }
    Ok((keys, entries))
}

struct Filter {
    prefix: Option<String>,
    glob: Option<Glob>,
    types: Vec<String>,
}

impl Filter {
    fn new(request: &JsonObject) -> Result<Self> {
        let slashed = |value: &str| value.replace('\\', "/").to_lowercase();
        Ok(Self {
            prefix: optional_text(request, "pathPrefix")
                .filter(|p| !p.is_empty())
                .map(slashed),
            glob: optional_text(request, "glob")
                .filter(|p| !p.is_empty())
                .map(|pattern| Glob::new(&slashed(pattern)))
                .transpose()?,
            types: strings(request, "fileTypes")
                .into_iter()
                .map(|value| match value.starts_with('.') {
                    true => value.to_lowercase(),
                    false => format!(".{}", value.to_lowercase()),
                })
                .collect(),
        })
    }

    fn matches(&self, name: &str) -> bool {
        let normalized = name.replace('\\', "/").to_lowercase();
        self.prefix
            .as_ref()
            .is_none_or(|prefix| normalized.starts_with(prefix))
            && self
                .glob
                .as_ref()
                .is_none_or(|glob| glob.matches(&normalized))
            && (self.types.is_empty() || self.types.iter().any(|t| normalized.ends_with(t)))
    }
}

/// The logical bytes of an entry; a stored range that needs no decoding is read as it is.
fn content(context: &Context, pack: &Pack, entry: usize) -> Result<Vec<u8>> {
    context.cancel.check()?;
    if pack.entry(entry).is_compressed {
        return payload(context, pack, entry);
    }
    pack.reader()
        .read_raw(entry)
        .map_err(|e| AutomationError::new(Code::IoAccess, e.0))
}

/// `readAutomationPayload`.
fn payload(context: &Context, pack: &Pack, entry: usize) -> Result<Vec<u8>> {
    pack.check_unchanged(CHANGED)?;
    let bytes = pack.read_payload(context, entry)?;
    pack.check_unchanged(CHANGED)?;
    Ok(bytes)
}

/// Both sides of one path, and whether their contents differ.
fn compare(
    context: &Context,
    packs: &Packs,
    before: Option<usize>,
    after: Option<usize>,
    hashes: bool,
) -> Result<(Option<Side>, Option<Side>, bool)> {
    let side = |entry: usize, bytes: &[u8]| Side {
        entry,
        sha256: sha256_hex(bytes),
        logical_size: bytes.len() as u64,
    };
    match (before, after) {
        // Without details the hashes of a path both packs have are not used.
        (Some(before), Some(after)) if !hashes => {
            let (old, new) = (packs.before.entry(before), packs.after.entry(after));
            let stored = |entry: usize, size: u64| Side {
                entry,
                sha256: String::new(),
                logical_size: size,
            };
            if !old.is_compressed && !new.is_compressed && old.file_size != new.file_size {
                return Ok((
                    Some(stored(before, u64::from(old.file_size))),
                    Some(stored(after, u64::from(new.file_size))),
                    true,
                ));
            }
            let first = content(context, &packs.before, before)?;
            let second = content(context, &packs.after, after)?;
            Ok((
                Some(stored(before, first.len() as u64)),
                Some(stored(after, second.len() as u64)),
                first != second,
            ))
        }
        _ => {
            let before = before
                .map(|at| Ok::<_, AutomationError>(side(at, &content(context, &packs.before, at)?)))
                .transpose()?;
            let after = after
                .map(|at| Ok::<_, AutomationError>(side(at, &content(context, &packs.after, at)?)))
                .transpose()?;
            let differ = match (&before, &after) {
                (Some(a), Some(b)) => a.sha256 != b.sha256,
                _ => true,
            };
            Ok((before, after, differ))
        }
    }
}

/// A removed and an added file with the same content are one moved file.
fn detect_moves(records: &mut [Record], packs: &Packs) {
    let mut groups: HashMap<(u64, String), (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (position, record) in records.iter().enumerate() {
        let side = match record.status {
            Status::Removed => &record.before,
            Status::Added => &record.after,
            _ => continue,
        };
        let Some(side) = side else { continue };
        let group = groups
            .entry((side.logical_size, side.sha256.clone()))
            .or_default();
        match record.status {
            Status::Removed => group.0.push(position),
            _ => group.1.push(position),
        }
    }
    for (removed, added) in groups.into_values() {
        let ambiguous = removed.len() > 1 || added.len() > 1;
        for (&removed, &added) in removed.iter().zip(&added) {
            records[removed].suppressed = true;
            let before = records[removed].before.clone();
            let from = records[removed].name(packs).to_string();
            let record = &mut records[added];
            record.status = Status::Moved;
            record.before = before;
            record.from = Some(from);
            record.ambiguous = ambiguous;
        }
    }
}

fn file_value(entry: &PackEntry, side: &Side) -> Value {
    object!(
        "storedSize" => entry.file_size,
        "logicalSize" => side.logical_size,
        "sha256" => &side.sha256,
        "compressed" => entry.is_compressed,
    )
}

fn metadata_differences(packs: &Packs) -> Value {
    let (before, after) = (packs.before.index(), packs.after.index());
    let values = |index: &whmm_core::pack::PackIndex| {
        let hex: String = index
            .header
            .header_buffer
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        [
            ("byteMask", Value::from(index.header.byte_mask)),
            ("refFileCount", Value::from(index.header.ref_file_count)),
            ("dependencies", Value::strings(&index.dependencies)),
            (
                "dependencyBytes",
                Value::from(sha256_hex(&index.dependency_bytes)),
            ),
            ("headerBuffer", Value::from(hex)),
            (
                "trailingBytes",
                object!(
                    "length" => index.trailing_bytes.len(),
                    "sha256" => sha256_hex(&index.trailing_bytes),
                ),
            ),
        ]
    };
    Value::Obj(
        values(before)
            .into_iter()
            .zip(values(after))
            .filter(|((_, old), (_, new))| old.to_json() != new.to_json())
            .map(|((key, old), (_, new))| {
                (key.to_string(), object!("before" => old, "after" => new))
            })
            .collect(),
    )
}

pub(super) fn diff(context: &Context, request: &JsonObject) -> Result<Outcome> {
    progress(
        context,
        "reading",
        0,
        2,
        "Reading before and after pack indexes".to_string(),
    );
    let packs = Packs {
        before: open_pack(context, text(request, "beforePath"))?,
        after: open_pack(context, text(request, "afterPath"))?,
    };
    let (before_keys, before_entries) = index_by_path(&packs.before)?;
    let (after_keys, after_entries) = index_by_path(&packs.after)?;
    let filter = Filter::new(request)?;
    let mut seen = HashSet::new();
    let mut keys: Vec<(Vec<u16>, &String)> = before_keys
        .iter()
        .chain(&after_keys)
        .filter(|key| seen.insert(key.as_str()))
        .filter(|key| {
            let entry = match after_entries.get(*key) {
                Some(&at) => packs.after.entry(at),
                None => packs.before.entry(before_entries[*key]),
            };
            filter.matches(&entry.name)
        })
        .map(|key| (key.encode_utf16().collect(), key))
        .collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    let total = keys.len();
    progress(
        context,
        "hashing",
        0,
        total,
        format!("Hashing {total} candidate paths"),
    );
    let details = flag(request, "details");
    let detect = flag(request, "detectMoves");
    let mut records: Vec<Record> = Vec::with_capacity(total);
    let (mut logical_delta, mut stored_delta) = (0i64, 0i64);
    for chunk in keys.chunks(CHUNK) {
        context.cancel.check()?;
        let compared: Vec<_> = chunk
            .par_iter()
            .map(|(_, key)| {
                compare(
                    context,
                    &packs,
                    before_entries.get(*key).copied(),
                    after_entries.get(*key).copied(),
                    details,
                )
            })
            .collect();
        for result in compared {
            let (before, after, differ) = result?;
            let status = match (&before, &after) {
                (None, _) => Status::Added,
                (_, None) => Status::Removed,
                _ if differ => Status::Changed,
                _ => Status::Identical,
            };
            let record = Record {
                before,
                after,
                status,
                from: None,
                ambiguous: false,
                suppressed: false,
            };
            let logical = |side: &Option<Side>| side.as_ref().map_or(0, |s| s.logical_size as i64);
            let stored = |entry: Option<&PackEntry>| entry.map_or(0, |e| i64::from(e.file_size));
            logical_delta += logical(&record.after) - logical(&record.before);
            stored_delta +=
                stored(record.after_entry(&packs)) - stored(record.before_entry(&packs));
            records.push(record);
        }
        let done = records.len();
        if done.is_multiple_of(CHUNK) || done == total {
            progress(
                context,
                "hashing",
                done,
                total,
                format!("Hashed {done} of {total} candidate paths"),
            );
        }
    }

    if detect {
        detect_moves(&mut records, &packs);
    }
    records.retain(|record| !record.suppressed);
    if detect {
        records.sort_by_cached_key(|record| SortName(pack_file_path_key(record.name(&packs))));
    }

    let total = records.len();
    progress(
        context,
        "semantic",
        0,
        total,
        format!("Comparing semantics for {total} changed paths"),
    );
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let semantic_offset = count(request, "semanticOffset");
    let semantic_limit = count(request, "semanticLimit");
    let reporting = optional_text(request, "reportPath").is_some();
    let mut diagnostics = Vec::new();
    let mut files = Vec::new();
    let mut report_files = Vec::new();
    let mut counts = [0usize; 5];
    let mut processed = 0;
    for chunk in records.chunks(CHUNK) {
        context.cancel.check()?;
        let semantics: Vec<_> = chunk
            .par_iter()
            .map(
                |record| match (record.status, &record.before, &record.after) {
                    (Status::Changed, Some(before), Some(after)) => {
                        context.cancel.check()?;
                        semantic::compare(context, &packs, before.entry, after.entry, details)
                    }
                    _ => Ok((None, Vec::new())),
                },
            )
            .collect();
        for (record, semantic) in chunk.iter().zip(semantics) {
            let (semantic, found) = semantic?;
            diagnostics.extend(found);
            counts[record.status as usize] += 1;
            let mut item = object!(
                "path" => record.name(&packs),
                "status" => record.status.as_str(),
            );
            if record.status == Status::Moved {
                item.set("from", record.from.as_deref().unwrap_or_default());
                item.set("to", record.name(&packs));
                if record.ambiguous {
                    item.set("ambiguous", true);
                }
            }
            if details {
                let value = |entry: Option<&PackEntry>, side: &Option<Side>| match (entry, side) {
                    (Some(entry), Some(side)) => file_value(entry, side),
                    _ => Value::Undefined,
                };
                item.set("before", value(record.before_entry(&packs), &record.before));
                item.set("after", value(record.after_entry(&packs), &record.after));
            }
            if let Some(semantic) = semantic {
                if reporting {
                    let mut full = item.clone();
                    full.set("semantic", semantic.clone());
                    report_files.push(full);
                }
                item.set(
                    "semantic",
                    match details {
                        true => semantic::preview(&semantic, semantic_offset, semantic_limit),
                        false => semantic,
                    },
                );
            } else if reporting {
                report_files.push(item.clone());
            }
            files.push(item);
        }
        processed += chunk.len();
        progress(
            context,
            "semantic",
            processed,
            total,
            format!("Processed {processed} of {total} changed paths"),
        );
    }

    let mut affected = None;
    if flag(request, "affectedUnits") {
        let result = affected::run(context, request, &packs, &records)?;
        diagnostics.extend(result.diagnostics.iter().cloned());
        affected = Some(result);
    }

    let metadata = metadata_differences(&packs);
    let metadata_changed = matches!(&metadata, Value::Obj(entries) if !entries.is_empty());
    let [added, removed, changed, identical, moved] = counts;
    let mut summary = object!(
        "added" => added,
        "removed" => removed,
        "changed" => changed,
        "identical" => identical,
    );
    if detect {
        summary.set("movedCount", moved);
    }
    summary.set("total", files.len());
    summary.set("logicalSizeDelta", logical_delta as f64);
    summary.set("storedSizeDelta", stored_delta as f64);
    summary.set("metadata", metadata);
    summary.set("packMetadataChanged", metadata_changed);
    let file_total = files.len();
    let end = offset.saturating_add(limit);
    let preview: Vec<Value> = files
        .drain(offset.min(file_total)..end.min(file_total))
        .collect();
    let mut data = object!(
        "before" => object!("path" => packs.before.path(), "fileCount" => packs.before.index().entries.len()),
        "after" => object!("path" => packs.after.path(), "fileCount" => packs.after.index().entries.len()),
        "summary" => summary,
        "hasChanges" => added > 0 || removed > 0 || changed > 0 || moved > 0 || metadata_changed,
        "total" => file_total,
        "offset" => offset,
        "limit" => limit,
        "nextOffset" => if end < file_total { Value::from(end) } else { Value::Null },
        "hasMore" => end < file_total,
        "files" => preview.clone(),
    );
    if let Some(affected) = &affected {
        data.set("affectedUnits", affected.data.clone());
    }
    if let Some(report_path) = optional_text(request, "reportPath") {
        let mut report = data.clone();
        report.set("files", report_files);
        report.set("preview", preview);
        let mut sources = vec![
            packs.before.path().to_string(),
            packs.after.path().to_string(),
        ];
        if let Some(affected) = affected {
            sources.extend(affected.source_paths);
            let mut full = affected.data;
            full.set("items", affected.report_items);
            report.set("affectedUnits", full);
        }
        let body = format!("{}\n", report.to_json_pretty());
        let written = publish(context, report_path, false, &sources, body.as_bytes())?;
        data.set("reportPath", written);
    }
    Ok(Outcome { data, diagnostics })
}

/// `localeCompare` as a sort key.
#[derive(PartialEq, Eq)]
struct SortName(String);

impl PartialOrd for SortName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for SortName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        collation::compare(&self.0, &other.0)
    }
}
