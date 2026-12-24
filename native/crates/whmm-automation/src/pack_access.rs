//! `packAccess.ts`: opening a pack under the policy, finding entries and reading payloads.
use std::fs::File;
use std::path::Path;
use std::sync::atomic::Ordering;

use whmm_backend::file_identity::{self, RawStat};
use whmm_core::pack::{
    read_pack_index_from, PackEntry, PackError, PackGame, PackIndex, PackReader,
    DEFAULT_MAX_INDEX_BYTES,
};

use crate::context::Context;
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::object;
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};

pub struct Pack {
    reader: PackReader,
    /// The path the request named, for error details.
    requested: String,
    /// The file as it was opened, when the request is pinned to it (the cache service).
    identity: Option<RawStat>,
}

pub fn open_pack(context: &Context, requested: &str) -> Result<Pack> {
    open(context, requested, context.use_cache, context.use_cache)
}

/// The source pack of an operation that writes. Such operations bypass the cache service, but the file is still pinned,
/// so that nothing is published from a source that changed while it was being read.
pub fn open_source_pack(context: &Context, requested: &str) -> Result<Pack> {
    open(context, requested, false, true)
}

fn open(context: &Context, requested: &str, cached: bool, pin: bool) -> Result<Pack> {
    let canonical = context.policy.assert_read_path(requested)?;
    let meta = std::fs::metadata(&canonical).map_err(|e| fs_error(&e, "stat", &canonical))?;
    let invalid = |message: String| {
        AutomationError::with(Code::Validation, message, object!("packPath" => requested))
    };
    if !meta.is_file() {
        return Err(if cached {
            AutomationError::new(
                Code::IoAccess,
                format!("Path is not a regular file: {canonical}"),
            )
        } else {
            invalid(format!(
                "Invalid pack {canonical}: path is not a regular file"
            ))
        });
    }
    let file = File::open(&canonical).map_err(|e| fs_error(&e, "open", &canonical))?;
    if cached {
        context.pack_index_misses.fetch_add(1, Ordering::Relaxed);
    }
    let identity = if pin {
        Some(
            file_identity::stat(Path::new(&canonical))
                .map_err(|e| fs_error(&e, "stat", &canonical))?,
        )
    } else {
        None
    };
    let size = file
        .metadata()
        .map_err(|e| fs_error(&e, "fstat", &canonical))?
        .len();
    let index = read_pack_index_from(
        &file,
        size,
        &canonical,
        canonical.clone(),
        PackGame::Wh3,
        DEFAULT_MAX_INDEX_BYTES,
    )
    .map_err(|e| invalid(e.0))?;
    let pack = Pack {
        reader: PackReader::from_parts(file, index),
        requested: requested.to_string(),
        identity,
    };
    pack.check_unchanged("Pack changed while its index was being read")?;
    Ok(pack)
}

impl Pack {
    pub fn index(&self) -> &PackIndex {
        self.reader.index()
    }

    pub fn path(&self) -> &str {
        &self.index().path
    }

    /// Fails when the file at the pack's path is no longer the one that was read.
    pub fn check_unchanged(&self, message: &str) -> Result<()> {
        check_identity(&self.identity, self.path(), &self.requested, message)
    }

    /// `findAutomationPackEntry`: the index of the entry.
    pub fn find_entry(&self, input: &str) -> Result<usize> {
        let wanted = pack_file_path_key(&normalize_internal_pack_path(input)?);
        let mut matches = self
            .index()
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| pack_file_path_key(&entry.name) == wanted)
            .map(|(index, _)| index);
        match (matches.next(), matches.next()) {
            (None, _) => Err(AutomationError::new(
                Code::Validation,
                format!("Packed file not found: {input}"),
            )),
            (Some(_), Some(_)) => Err(AutomationError::new(
                Code::Conflict,
                format!("Packed file path is ambiguous: {input}"),
            )),
            (Some(found), None) => Ok(found),
        }
    }

    pub fn entry(&self, index: usize) -> &PackEntry {
        &self.index().entries[index]
    }

    /// `readAutomationPayload` without the snapshot checks, which the caller makes around its reads.
    pub fn read_payload(&self, context: &Context, index: usize) -> Result<Vec<u8>> {
        read_payload(context, &self.reader, index)
    }

    /// Closes the file and keeps what is needed to read it again.
    pub fn close(self) -> ClosedPack {
        let (_, index) = self.reader.into_parts();
        ClosedPack {
            index,
            requested: self.requested,
            identity: self.identity,
        }
    }

    pub fn reader(&self) -> &PackReader {
        &self.reader
    }
}

/// `readAutomationPayload` on any open pack.
pub fn read_payload(context: &Context, reader: &PackReader, index: usize) -> Result<Vec<u8>> {
    context.cancel.check()?;
    reader
        .read_payload(index, context.max_payload_bytes)
        .map_err(|error| payload_error(error, &reader.index().entries[index].name))
}

pub fn payload_error(error: PackError, name: &str) -> AutomationError {
    let lower = error.0.to_lowercase();
    let code = if lower.contains("not available") || lower.contains("unsupported codec") {
        Code::Unsupported
    } else {
        Code::Validation
    };
    AutomationError::with(code, error.0, object!("filePath" => name))
}

fn check_identity(
    expected: &Option<RawStat>,
    path: &str,
    requested: &str,
    message: &str,
) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let current = file_identity::stat(Path::new(path)).map_err(|e| fs_error(&e, "stat", path))?;
    let same = current.dev == expected.dev
        && current.ino == expected.ino
        && current.size == expected.size
        && current.mtime_ns == expected.mtime_ns
        && current.ctime_ns == expected.ctime_ns;
    if same {
        Ok(())
    } else {
        Err(AutomationError::with(
            Code::Conflict,
            message,
            object!("packPath" => requested),
        ))
    }
}

/// An opened pack whose file is closed again, for operations over more packs than should be open at once.
pub struct ClosedPack {
    index: PackIndex,
    requested: String,
    identity: Option<RawStat>,
}

impl ClosedPack {
    pub fn index(&self) -> &PackIndex {
        &self.index
    }

    pub fn path(&self) -> &str {
        &self.index.path
    }

    pub fn check_unchanged(&self, message: &str) -> Result<()> {
        check_identity(&self.identity, self.path(), &self.requested, message)
    }
}
