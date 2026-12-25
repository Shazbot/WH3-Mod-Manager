//! The Visuals DDS hover preview on Rust (S17-1c): `getVisualsDdsPreview` and the `whmm://visuals-dds` protocol body.
//!
//! `visuals_dds_preview` is a buffer command (`commandWithBuffers`): the PNG comes back as attachment 0, never as JSON
//! or base64. The adapter wraps it with `content-type: image/png` and `cache-control: public, max-age=31536000` (no
//! `immutable`, D-HOVER-HEADERS) and answers 404 when `found` is false.
//!
//! The mip is the last stored one whose longer edge is at least 512 (else the largest stored), decoded to RGBA under
//! the 16,777,216-pixel guard and encoded with the map's PNG encoder (level 3: pixel parity, not byte parity).
//!
//! An LRU of [`CAPACITY`] previews per backend, keyed `<sessionId>|<preferredPackPath or "">|<path, lower case>`.
//! Concurrent requests for one key share one build. A miss (no session, not found, undecodable) is **not** kept
//! (D-HOVER-MISS), so a file that appears later, or a session replaced under the same id, is found. `visuals_reset`
//! clears the LRU and replacing a session drops its entries.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[cfg(any(test, feature = "test-harness"))]
use serde::{Deserialize, Serialize};
use tokio::sync::OnceCell;
use whmm_core::js::lower;
use whmm_features::esf_map::dds::dds_hover_png;
use whmm_features::visuals::normalize_pack_file_path;

use super::{lock, VisualsSession};
#[cfg(any(test, feature = "test-harness"))]
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_buffer_commands;
use crate::Backend;

/// Previews kept (`VISUALS_DDS_PREVIEW_CACHE_LIMIT`).
pub(crate) const CAPACITY: usize = 48;

type Preview = Option<Arc<Vec<u8>>>;
type Cell = Arc<OnceCell<Preview>>;

#[derive(Default)]
struct Lru {
    /// The kept previews with the session each was built for.
    done: HashMap<String, (String, Arc<Vec<u8>>)>,
    /// `done`'s keys, least recently used first.
    order: Vec<String>,
    /// Builds in progress, so concurrent requests share one. They do not count toward [`CAPACITY`] and a miss never
    /// leaves one behind.
    building: HashMap<String, (String, Cell)>,
}

/// The hover previews of a backend.
#[derive(Default)]
pub(crate) struct DdsPreviews {
    lru: Mutex<Lru>,
    /// Builds started (tests).
    #[cfg(test)]
    pub(crate) builds: std::sync::atomic::AtomicUsize,
}

impl DdsPreviews {
    /// A kept preview (moved to the most recent end), else the build in progress for the key, else a new build slot.
    fn lookup(&self, key: &str, session_id: &str) -> Result<Arc<Vec<u8>>, Cell> {
        let mut lru = lock(&self.lru);
        if let Some((_, png)) = lru.done.get(key) {
            let png = png.clone();
            lru.order.retain(|known| known != key);
            lru.order.push(key.to_string());
            return Ok(png);
        }
        let (_, cell) = lru.building.entry(key.to_string()).or_insert_with(|| (session_id.to_string(), Arc::default()));
        Err(cell.clone())
    }

    /// Ends a build: its slot goes, and a found preview is kept (and the oldest beyond [`CAPACITY`] dropped) unless the
    /// slot was cleared meanwhile (a reset, or the session was replaced).
    fn finish(&self, key: &str, session_id: &str, cell: &Cell, preview: &Preview) {
        let mut lru = lock(&self.lru);
        let current = lru.building.get(key).is_some_and(|(_, slot)| Arc::ptr_eq(slot, cell));
        if !current {
            return;
        }
        lru.building.remove(key);
        let Some(png) = preview else { return };
        lru.done.insert(key.to_string(), (session_id.to_string(), png.clone()));
        lru.order.retain(|known| known != key);
        lru.order.push(key.to_string());
        while lru.order.len() > CAPACITY {
            let oldest = lru.order.remove(0);
            lru.done.remove(&oldest);
        }
    }

    /// The previews and builds of one session (it was replaced under the same id).
    pub(crate) fn drop_session(&self, session_id: &str) {
        let mut lru = lock(&self.lru);
        lru.done.retain(|_, (id, _)| id != session_id);
        lru.building.retain(|_, (id, _)| id != session_id);
        let Lru { done, order, .. } = &mut *lru;
        order.retain(|key| done.contains_key(key));
    }

    pub(crate) fn clear(&self) {
        let mut lru = lock(&self.lru);
        lru.done.clear();
        lru.order.clear();
        lru.building.clear();
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> Vec<String> {
        lock(&self.lru).order.clone()
    }

    /// The PNG of a DDS file, or `None` for a miss. Shares one build between concurrent callers.
    pub(crate) async fn get(&self, backend: &Backend, session_id: &str, path: &str, preferred: Option<&str>) -> Preview {
        let key = format!("{session_id}|{}|{}", preferred.unwrap_or(""), lower(&normalize_pack_file_path(path)));
        let cell = match self.lookup(&key, session_id) {
            Ok(png) => return Some(png),
            Err(cell) => cell,
        };
        let preview = cell
            .get_or_init(|| async {
                #[cfg(test)]
                self.builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let session = backend.shared.visuals_sessions.get(session_id)?;
                let (path, preferred) = (path.to_string(), preferred.map(str::to_string));
                backend.spawn_cpu(move || build(&session, &path, preferred.as_deref())).await.ok().flatten()
            })
            .await
            .clone();
        self.finish(&key, session_id, &cell, &preview);
        preview
    }
}

/// Resolve (no `.variantmeshdefinition` completion), read, decode and encode. Any failure is a miss.
fn build(session: &Arc<VisualsSession>, path: &str, preferred: Option<&str>) -> Preview {
    let found = session.resolve(path, false, preferred).found?;
    let result = session.read_found(&found).and_then(|bytes| dds_hover_png(&bytes));
    match result {
        Ok(png) => Some(Arc::new(png)),
        Err(message) => {
            log::error!("Failed to build Visuals DDS preview: {path} {message}");
            None
        }
    }
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsDdsPreviewArgs {
    pub session_id: String,
    /// The path as the URL carried it (any spelling; normalized here).
    pub path: String,
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsDdsPreviewResult {
    /// True: attachment 0 is the PNG. False: the adapter answers 404 (no session, not found, not previewable).
    pub found: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// `getVisualsDdsPreview`. A buffer command: call it through `commandWithBuffers`; the PNG is `buffers[0]`.
pub async fn visuals_dds_preview(
    ctx: CommandContext,
    args: VisualsDdsPreviewArgs,
    _buffers: Vec<Vec<u8>>,
) -> Result<(VisualsDdsPreviewResult, Vec<Vec<u8>>), CommandError> {
    let backend = ctx.backend();
    let preview = backend
        .shared
        .visuals_dds
        .get(backend, &args.session_id, &args.path, args.preferred_pack_path.as_deref())
        .await;
    Ok(match preview {
        Some(png) => (VisualsDdsPreviewResult { found: true }, vec![png.as_ref().clone()]),
        None => (VisualsDdsPreviewResult { found: false }, Vec::new()),
    })
}

#[cfg(any(test, feature = "test-harness"))]
pub(super) fn commands() -> Vec<Command> {
    collect_buffer_commands![visuals_dds_preview]
}
