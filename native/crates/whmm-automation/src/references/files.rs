//! Reading the packs of an environment: a bounded pool of open files, shared between threads.
use std::fs::File;
use std::sync::{Arc, Mutex};

use whmm_core::compression::PayloadHead;
use whmm_core::pack::{read_payload_from, read_payload_head_from, read_prefix_from};

use crate::context::Context;
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::object;
use crate::pack_access::{payload_error, ClosedPack};

pub const MAX_OPEN_FILES: usize = 64;

/// The most recently used last.
#[derive(Default)]
pub struct FilePool(Mutex<Vec<(String, Arc<File>)>>);

impl FilePool {
    fn open(&self, path: &str) -> Result<Arc<File>> {
        let mut files = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(position) = files.iter().position(|(open, _)| open == path) {
            let found = files.remove(position);
            let file = found.1.clone();
            files.push(found);
            return Ok(file);
        }
        let file = Arc::new(File::open(path).map_err(|e| fs_error(&e, "open", path))?);
        if files.len() >= MAX_OPEN_FILES {
            files.remove(0);
        }
        files.push((path.to_string(), file.clone()));
        Ok(file)
    }

    #[cfg(test)]
    pub(super) fn open_count(&self) -> usize {
        self.0.lock().map_or(0, |files| files.len())
    }

    /// `readAutomationPayload`.
    pub fn payload(&self, context: &Context, pack: &ClosedPack, entry: usize) -> Result<Vec<u8>> {
        context.cancel.check()?;
        let file = self.open(pack.path())?;
        read_payload_from(&*file, pack.index(), entry, context.max_payload_bytes)
            .map_err(|error| payload_error(error, &pack.index().entries[entry].name))
    }

    /// The start and the length of a compressed entry, failing as [`FilePool::payload`] does.
    pub fn payload_head<const N: usize>(
        &self,
        context: &Context,
        pack: &ClosedPack,
        entry: usize,
    ) -> Result<PayloadHead<N>> {
        context.cancel.check()?;
        let file = self.open(pack.path())?;
        read_payload_head_from(&*file, pack.index(), entry, context.max_payload_bytes)
            .map_err(|error| payload_error(error, &pack.index().entries[entry].name))
    }

    /// `length` bytes at `offset` of an entry as it is stored, which the caller has checked to lie within it.
    pub fn range(
        &self,
        pack: &ClosedPack,
        entry: usize,
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>> {
        let file = self.open(pack.path())?;
        let start = pack.index().entries[entry].start_pos.saturating_add(offset);
        let mut bytes = vec![0; length];
        let mut done = 0;
        while done < length {
            let read =
                whmm_core::pack::ReadAt::read_at(&*file, &mut bytes[done..], start + done as u64)
                    .map_err(|e| fs_error(&e, "read", pack.path()))?;
            if read == 0 {
                return Err(AutomationError::new(
                    Code::Validation,
                    "Unexpected end of pack file",
                ));
            }
            done += read;
        }
        Ok(bytes)
    }

    /// `readAutomationPayloadPrefix`: the first bytes of an uncompressed entry.
    pub fn prefix(&self, pack: &ClosedPack, entry: usize, max_bytes: u64) -> Result<Vec<u8>> {
        let file = self.open(pack.path())?;
        read_prefix_from(&*file, pack.index(), entry, max_bytes).map_err(|error| {
            AutomationError::with(
                Code::IoAccess,
                error.0,
                object!("filePath" => &pack.index().entries[entry].name),
            )
        })
    }
}
