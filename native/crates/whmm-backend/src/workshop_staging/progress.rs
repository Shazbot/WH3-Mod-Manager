use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::backend::CommandContext;
use crate::events::WorkshopStagingProgressEvent;

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagingProgress {
    pub phase: String,
    #[specta(type = f64)]
    pub current: u64,
    #[specta(type = f64)]
    pub total: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub file_index: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub file_count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub bytes_copied: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mod_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub mods_done: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<f64>)]
    pub mods_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_cache: Option<bool>,
}

impl StagingProgress {
    pub fn new(phase: &str, current: usize, total: usize) -> Self {
        Self {
            phase: phase.into(),
            current: current as u64,
            total: total as u64,
            file_index: None,
            file_count: None,
            bytes_copied: None,
            total_bytes: None,
            mod_name: None,
            message: None,
            fraction: None,
            mods_done: None,
            mods_total: None,
            from_cache: None,
        }
    }
}

pub fn emit(ctx: &CommandContext, progress: StagingProgress) {
    ctx.emit(&WorkshopStagingProgressEvent {
        request_id: ctx.request_id().map(str::to_owned),
        progress,
    });
}

type OptimizerProgressCallback =
    Arc<dyn Fn(&crate::workshop_optimizer::optimizer::WorkshopOptimizerProgress) + Send + Sync>;

#[derive(Default)]
pub(crate) struct OptimizerProgressObservers {
    observers: Mutex<HashMap<String, OptimizerProgressCallback>>,
}

pub(crate) struct OptimizerProgressGuard<'a> {
    owner: &'a OptimizerProgressObservers,
    request_id: String,
    callback: OptimizerProgressCallback,
}

impl OptimizerProgressObservers {
    pub(crate) fn subscribe(
        &self,
        request_id: String,
        callback: OptimizerProgressCallback,
    ) -> OptimizerProgressGuard<'_> {
        if let Ok(mut observers) = self.observers.lock() {
            observers.insert(request_id.clone(), callback.clone());
        }
        OptimizerProgressGuard {
            owner: self,
            request_id,
            callback,
        }
    }

    pub(crate) fn publish(
        &self,
        event: &crate::workshop_optimizer::optimizer::WorkshopOptimizerProgress,
    ) {
        let callback = self
            .observers
            .lock()
            .ok()
            .and_then(|observers| observers.get(&event.request_id).cloned());
        if let Some(callback) = callback {
            callback(event);
        }
    }
}

impl Drop for OptimizerProgressGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut observers) = self.owner.observers.lock() {
            if observers
                .get(&self.request_id)
                .is_some_and(|current| Arc::ptr_eq(current, &self.callback))
            {
                observers.remove(&self.request_id);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Zero,
    Copy,
    CopyCompress,
}

pub struct Model {
    names: Vec<String>,
    kinds: Vec<Kind>,
    sizes: Vec<f64>,
    progress: Vec<f64>,
    done: Vec<bool>,
    highest: f64,
}

impl Model {
    pub fn new(entries: &[super::plan::PlanEntry], compress: bool) -> Self {
        Self {
            names: entries.iter().map(|e| e.name.to_lowercase()).collect(),
            kinds: entries
                .iter()
                .map(|e| {
                    if e.action == "unchanged" {
                        Kind::Zero
                    } else if compress && e.action == "copy" {
                        Kind::CopyCompress
                    } else {
                        Kind::Copy
                    }
                })
                .collect(),
            sizes: entries.iter().map(|e| e.source_size as f64).collect(),
            progress: vec![0.0; entries.len()],
            done: vec![false; entries.len()],
            highest: 0.0,
        }
    }
    fn weight(kind: Kind, bytes: f64) -> f64 {
        if matches!(kind, Kind::Zero) {
            return 0.0;
        }
        let rate = match kind {
            Kind::Zero => 0.0,
            Kind::Copy => 0.01,
            Kind::CopyCompress => 0.07,
        };
        (bytes / (1024.0 * 1024.0) * rate).max(0.5)
    }
    pub fn counts(&self) -> (u64, u64) {
        let total = self
            .progress
            .iter()
            .zip(&self.kinds)
            .filter(|(_, kind)| !matches!(kind, Kind::Zero))
            .count() as u64;
        let done = self
            .done
            .iter()
            .zip(&self.kinds)
            .filter(|(done, kind)| **done && !matches!(kind, Kind::Zero))
            .count() as u64;
        (done, total)
    }
    pub fn update(&mut self, name: &str, phase: &str, within: f64) -> f64 {
        let key = name.to_lowercase();
        if let Some(i) = self.names.iter().position(|v| v == &key) {
            let (start, end) = match (self.kinds[i], phase) {
                (Kind::Zero, _) => (0.0, 0.0),
                (Kind::Copy, "copying") => (0.0, 1.0),
                (Kind::CopyCompress, "copying") => (0.0, 0.15),
                (Kind::CopyCompress, "compressing") => (0.15, 1.0),
                _ => (0.0, 0.0),
            };
            let phase = if within.is_finite() {
                within.clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.progress[i] = self.progress[i].max(start + (end - start) * phase);
        }
        self.overall()
    }
    pub fn complete(&mut self, name: &str) {
        if let Some(i) = self.names.iter().position(|v| v == &name.to_lowercase()) {
            self.progress[i] = 1.0;
            self.done[i] = true;
        }
    }
    pub fn overall(&mut self) -> f64 {
        let mut all = 0.0;
        let mut sum = 0.0;
        for i in 0..self.names.len() {
            let weight = Self::weight(self.kinds[i], self.sizes[i]);
            all += weight;
            sum += weight * if self.done[i] { 1.0 } else { self.progress[i] };
        }
        if all > 0.0 {
            self.highest = self.highest.max((sum / all).clamp(0.0, 1.0));
        }
        self.highest
    }
}
