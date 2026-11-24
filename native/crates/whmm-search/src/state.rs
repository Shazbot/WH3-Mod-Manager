//! The mutable accounting of one run: limits, counts, de-duplication, warnings, batches and progress
//! (`makeEngineContext` and `makeBatchEmitter` of `run.ts`).
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::model::*;

/// What `addResult` tells the engine to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    StopFile,
    StopTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Canceled,
    Complete,
    Stopped,
}

const BATCH_SIZE: usize = 200;
const BATCH_DELAY: Duration = Duration::from_millis(250);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(50);

pub struct State<'a> {
    pub input: &'a SearchInput,
    pub report: &'a dyn Report,
    pub results: Vec<SearchResult>,
    pub counts: ResultCounts,
    pub warnings: Vec<String>,
    warning_set: HashSet<String>,
    pub skipped_files: Vec<SkippedFile>,
    skipped_keys: HashSet<String>,
    target_counts: HashMap<String, usize>,
    file_counts: HashMap<String, usize>,
    scanned_files: HashSet<String>,
    pub truncated: bool,
    pub global_limit_reached: bool,
    pub files_scanned: u32,
    pub targets_searched: u32,
    pub progress: SearchProgress,
    start: Instant,
    flushed: usize,
    pending_since: Option<Instant>,
    last_progress: Option<(Instant, Stage, u32)>,
}

impl<'a> State<'a> {
    pub fn new(input: &'a SearchInput, report: &'a dyn Report, start: Instant) -> Self {
        Self {
            input,
            report,
            results: Vec::new(),
            counts: ResultCounts::default(),
            warnings: Vec::new(),
            warning_set: HashSet::new(),
            skipped_files: Vec::new(),
            skipped_keys: HashSet::new(),
            target_counts: HashMap::new(),
            file_counts: HashMap::new(),
            scanned_files: HashSet::new(),
            truncated: false,
            global_limit_reached: false,
            files_scanned: 0,
            targets_searched: 0,
            progress: SearchProgress {
                stage: Stage::Planning,
                targets_done: 0,
                targets_total: input.targets.len() as u32,
                files_scanned: 0,
                current_label: None,
                result_count: 0,
                elapsed_ms: 0.0,
            },
            start,
            flushed: 0,
            pending_since: None,
            last_progress: None,
        }
    }

    pub fn is_canceled(&self) -> bool {
        self.report.cancelled()
    }

    pub fn elapsed_ms(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }

    /// Sends the current progress. Stage and target changes and the final report always go out; the rest at most
    /// every 50 ms (the TypeScript side throttles again for the renderer).
    pub fn send_progress(&mut self, force: bool) {
        let now = Instant::now();
        let boundary = self
            .last_progress
            .is_none_or(|(_, stage, done)| stage != self.progress.stage || done != self.progress.targets_done);
        let recent = self.last_progress.is_some_and(|(at, _, _)| now.duration_since(at) < PROGRESS_INTERVAL);
        if !force && !boundary && recent {
            return;
        }
        self.progress.elapsed_ms = self.elapsed_ms();
        self.last_progress = Some((now, self.progress.stage, self.progress.targets_done));
        self.report.progress(&self.progress);
    }

    /// `report(stage, targetIndex, label)` of `runGlobalSearch`.
    pub fn report_stage(&mut self, stage: Stage, target_index: u32, label: Option<&str>) {
        self.progress.stage = stage;
        self.progress.targets_done = target_index;
        self.progress.targets_total = self.input.targets.len() as u32;
        self.progress.current_label = label.map(str::to_string);
        self.send_progress(stage == Stage::Done);
    }

    pub fn flush(&mut self) {
        self.pending_since = None;
        if self.flushed >= self.results.len() {
            return;
        }
        self.report.results(&self.results[self.flushed..]);
        self.flushed = self.results.len();
    }

    /// Flushes a batch that has waited long enough (there is no timer in the engine).
    pub fn tick(&mut self) {
        if self.pending_since.is_some_and(|since| since.elapsed() >= BATCH_DELAY) {
            self.flush();
        }
    }

    pub fn add_warning(&mut self, warning: impl Into<String>) {
        let warning = warning.into();
        if warning.is_empty() {
            return;
        }
        if self.warning_set.insert(warning.clone()) {
            self.warnings.push(warning);
        }
    }

    pub fn add_skipped(&mut self, pack_path: &str, file_path: &str, reason: SkipReason) {
        let tag = match reason {
            SkipReason::TooLarge => "tooLarge",
            SkipReason::Unreadable => "unreadable",
        };
        let key = format!("{}\0{}\0{tag}", pack_path.to_lowercase(), file_path.to_lowercase());
        if !self.skipped_keys.insert(key) {
            return;
        }
        self.skipped_files.push(SkippedFile { pack_path: pack_path.to_string(), file_path: file_path.to_string(), reason });
    }

    pub fn mark_truncated(&mut self) {
        self.truncated = true;
    }

    pub fn mark_file(&mut self, target_id: &str, pack_path: &str, file_path: &str) {
        let key = format!("{target_id}\0{}\0{}", pack_path.to_lowercase(), file_path.to_lowercase());
        if !self.scanned_files.insert(key) {
            return;
        }
        self.files_scanned += 1;
        self.progress.files_scanned = self.files_scanned;
        self.send_progress(false);
        self.tick();
    }

    /// `addResult` with the same order of checks as the TypeScript.
    pub fn add_result(&mut self, target_id: &str, result: SearchResult) -> Outcome {
        let max_results = self.input.max_results;
        let max_per_target = self.input.max_results_per_target;
        let max_per_file = self.input.max_results_per_file;
        if self.results.len() as f64 >= max_results {
            self.truncated = true;
            return Outcome::StopTarget;
        }
        let target_count = self.target_counts.get(target_id).copied().unwrap_or(0);
        if target_count as f64 >= max_per_target {
            self.truncated = true;
            return Outcome::StopTarget;
        }
        let file_key = format!("{target_id}\0{}\0{}", result.pack_path().to_lowercase(), result.file_path().to_lowercase());
        let file_count = self.file_counts.get(&file_key).copied().unwrap_or(0);
        if file_count as f64 >= max_per_file {
            self.truncated = true;
            return Outcome::StopFile;
        }
        self.counts.bump(result.kind());
        self.results.push(result);
        self.target_counts.insert(target_id.to_string(), target_count + 1);
        self.file_counts.insert(file_key, file_count + 1);
        self.progress.result_count = self.results.len() as u32;
        if self.results.len() - self.flushed >= BATCH_SIZE {
            self.flush();
        } else {
            self.pending_since.get_or_insert_with(Instant::now);
            self.tick();
        }
        self.send_progress(false);
        if self.results.len() as f64 >= max_results {
            self.truncated = true;
            self.global_limit_reached = true;
            return Outcome::StopTarget;
        }
        if (target_count + 1) as f64 >= max_per_target {
            self.truncated = true;
            return Outcome::StopTarget;
        }
        Outcome::Continue
    }
}
