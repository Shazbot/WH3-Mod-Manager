use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::backend::CommandContext;
use crate::events::WorkshopStagingProgressEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum StagingPhase {
    Planning,
    Pruning,
    Copying,
    Compressing,
    Optimizing,
    Checkpointing,
    Completed,
    Canceled,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagingProgress {
    pub phase: StagingPhase,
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
    pub fn new(phase: StagingPhase, current: usize, total: usize) -> Self {
        Self {
            phase,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Zero,
    Copy,
    CopyCompress,
    Optimize,
    Restore,
}

pub struct Model {
    names: Vec<String>,
    kinds: Vec<Kind>,
    weights: Vec<f64>,
    progress: Vec<f64>,
    floors: Vec<f64>,
    done: Vec<bool>,
    highest: f64,
}

impl Model {
    pub fn new(entries: &[super::plan::PlanEntry], compress: bool) -> Self {
        let names = entries.iter().map(|e| e.name.to_lowercase()).collect();
        let kinds = entries
            .iter()
            .map(|e| {
                if e.action == "unchanged" {
                    Kind::Zero
                } else if e.action == "copy" && e.optimizer_plan.is_some() {
                    if e.optimizer_plan
                        .as_ref()
                        .and_then(|p| p.cached)
                        .unwrap_or(false)
                    {
                        Kind::Restore
                    } else {
                        Kind::Optimize
                    }
                } else if compress && e.action == "copy" {
                    Kind::CopyCompress
                } else {
                    Kind::Copy
                }
            })
            .collect::<Vec<_>>();
        let sizes = entries
            .iter()
            .map(|e| e.source_size as f64)
            .collect::<Vec<_>>();
        let weights = kinds
            .iter()
            .zip(&sizes)
            .map(|(kind, bytes)| Self::weight(*kind, *bytes))
            .collect();
        Self {
            names,
            kinds,
            weights,
            progress: vec![0.0; entries.len()],
            floors: vec![0.0; entries.len()],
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
            Kind::Optimize => 0.17,
            Kind::Restore => 0.005,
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
                (Kind::Copy, "copying") | (Kind::Restore, "copying") => (0.0, 1.0),
                (Kind::CopyCompress, "copying") => (0.0, 0.15),
                (Kind::CopyCompress, "compressing") => (0.15, 1.0),
                (Kind::Optimize, "optimizing") => (0.0, 0.97),
                (Kind::Optimize, "copying") => (0.97, 1.0),
                _ => (0.0, 0.0),
            };
            let phase = if within.is_finite() {
                within.clamp(0.0, 1.0)
            } else {
                0.0
            };
            self.progress[i] = self.progress[i]
                .max(self.floors[i] + (1.0 - self.floors[i]) * (start + (end - start) * phase));
        }
        self.overall()
    }
    pub fn change_kind(&mut self, name: &str, kind: &str) {
        if let Some(i) = self.names.iter().position(|v| v == &name.to_lowercase()) {
            let kind = match kind {
                "optimize" => Kind::Optimize,
                "restore" => Kind::Restore,
                "copyCompress" => Kind::CopyCompress,
                _ => Kind::Copy,
            };
            if self.kinds[i] == kind {
                return;
            }
            self.floors[i] = self.progress[i];
            self.kinds[i] = kind;
        }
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
            let weight = self.weights[i];
            all += weight;
            sum += weight * if self.done[i] { 1.0 } else { self.progress[i] };
        }
        if all > 0.0 {
            self.highest = self.highest.max((sum / all).clamp(0.0, 1.0));
        }
        self.highest
    }
}

#[cfg(test)]
mod tests {
    use super::Model;
    use crate::workshop_staging::manifest::Fingerprint;
    use crate::workshop_staging::plan::{OptimizerPlan, PlanEntry};

    fn entry(name: &str, cached: Option<bool>) -> PlanEntry {
        PlanEntry {
            name: name.into(),
            source_path: format!("C:\\mods\\{name}"),
            destination_path: format!("C:\\game\\{name}"),
            source_size: 100 * 1024 * 1024,
            source_mtime_ms: 1.0,
            source_fingerprint: Fingerprint {
                size: 100 * 1024 * 1024,
                mtime_ms: 1.0,
            },
            action: "copy".into(),
            optimizer_plan: cached.map(|cached| OptimizerPlan {
                key: "k".into(),
                cached: Some(cached),
                plan_id: "p".into(),
            }),
        }
    }

    #[test]
    fn optimize_restore_and_change_kind_match_legacy_progress_bands() {
        let mut model = Model::new(&[entry("opt.pack", Some(false))], false);
        let initial_weight = model.weights[0];

        let optimize = model.update("opt.pack", "optimizing", 0.5);
        assert!((optimize - 0.485).abs() < 1e-9);
        let copy_start = model.update("opt.pack", "copying", 0.0);
        assert!((copy_start - 0.97).abs() < 1e-9);
        model.change_kind("opt.pack", "copyCompress");
        assert_eq!(model.weights[0], initial_weight);
        let unchanged_floor = model.update("opt.pack", "copying", 0.0);
        assert!(unchanged_floor >= copy_start);
        let compress_start = model.update("opt.pack", "compressing", 0.0);
        assert!(compress_start >= unchanged_floor);

        let mut same = Model::new(&[entry("same.pack", Some(false))], false);
        same.update("same.pack", "optimizing", 0.5);
        same.change_kind("same.pack", "optimize");
        assert_eq!(same.floors[0], 0.0);

        let mut restore = Model::new(&[entry("restore.pack", Some(true))], false);
        assert!((restore.update("restore.pack", "copying", 0.5) - 0.5).abs() < 1e-9);
    }
}
