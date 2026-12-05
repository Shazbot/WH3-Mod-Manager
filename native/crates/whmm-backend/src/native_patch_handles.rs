//! Handles for native patch data that stays in backend memory (S8-2): the terminal flow contributions a launch produced
//! (up to 160 MiB each) and the prepared launch plan (up to 512 MiB of payload bytes). Large bytes never cross JSON.
//!
//! Lifetime: a handle is an opaque string, never reused in this process. A *contributions* handle is created by
//! `flows_run_launch` (opt-in) and consumed by `native_patches_prepare`; a *plan* handle is created by
//! `native_patches_prepare` and consumed by `native_patches_launch`. Taking a handle removes it, so a second use fails;
//! `native_patches_discard` drops either kind and is idempotent. Handles do not survive the process.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use whmm_native_patches::flow_merge::RuntimeContribution;
use whmm_native_patches::plan::NativePatchLaunchPlan;

enum Entry {
    Contributions(Vec<RuntimeContribution>),
    Plan(Arc<NativePatchLaunchPlan>),
}

#[derive(Default)]
struct Registry {
    next: u64,
    entries: HashMap<String, Entry>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default()))
}

fn insert(prefix: &str, entry: Entry) -> String {
    let mut registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry.next += 1;
    let id = format!("{prefix}-{}", registry.next);
    registry.entries.insert(id.clone(), entry);
    id
}

pub fn store_contributions(items: Vec<RuntimeContribution>) -> String {
    insert("np-contributions", Entry::Contributions(items))
}

pub fn store_plan(plan: Arc<NativePatchLaunchPlan>) -> String {
    insert("np-plan", Entry::Plan(plan))
}

fn take(id: &str) -> Option<Entry> {
    registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).entries.remove(id)
}

fn take_typed(id: &str, kind: &str, matches_kind: impl FnOnce(&Entry) -> bool) -> Result<Entry, String> {
    let mut registry = registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match registry.entries.entry(id.to_owned()) {
        std::collections::hash_map::Entry::Occupied(entry) if matches_kind(entry.get()) => Ok(entry.remove()),
        std::collections::hash_map::Entry::Occupied(_) => Err(format!("Native patch handle {id} is not a {kind} handle")),
        std::collections::hash_map::Entry::Vacant(_) => Err(format!("Unknown or already used native patch {kind} handle: {id}")),
    }
}

pub fn take_contributions(id: &str) -> Result<Vec<RuntimeContribution>, String> {
    match take_typed(id, "contributions", |entry| matches!(entry, Entry::Contributions(_)))? {
        Entry::Contributions(items) => Ok(items),
        Entry::Plan(_) => unreachable!(),
    }
}

pub fn take_plan(id: &str) -> Result<Arc<NativePatchLaunchPlan>, String> {
    match take_typed(id, "plan", |entry| matches!(entry, Entry::Plan(_)))? {
        Entry::Plan(plan) => Ok(plan),
        Entry::Contributions(_) => unreachable!(),
    }
}

/// Drops a handle of either kind; true when there was one.
pub fn discard(id: &str) -> bool {
    take(id).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_typed_and_consumed_only_once() {
        let handle = store_contributions(Vec::new());
        assert!(take_plan(&handle).is_err());
        assert!(take_contributions(&handle).unwrap().is_empty());
        assert!(take_contributions(&handle).is_err());
        let next = store_contributions(Vec::new());
        assert_ne!(handle, next);
        assert!(discard(&next));
        assert!(!discard(&next));
    }
}
