//! The error and notice shapes of the planner (`NativePatchIdentity`, `NativePatchSkippedPackage`,
//! `NativePatchPackageError`) and `skipFailedNativePatches` of `failurePolicy.ts`.
use std::sync::Arc;

use whmm_core::json::Json;

use crate::compose::package_id;
use crate::discovery::Candidate;
use crate::jsx::{array, get, text};
use crate::payloads::PreparedPackage;

/// `NativePatchIdentity`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NativePatchIdentity {
    pub package_id: String,
    pub package_name: Option<String>,
    pub source_pack_path: Option<String>,
    pub source_mod_name: Option<String>,
}

/// `NativePatchSkippedPackage`: an identity plus the policy (`warn` or `silent`) and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedNotice {
    pub identity: NativePatchIdentity,
    pub policy: String,
    pub message: String,
}

/// `NativePatchPackageError`: a failure that implicates packages (`package_ids`, empty: all selected ones).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativePatchPackageError {
    pub message: String,
    pub package_ids: Vec<String>,
    pub packages: Vec<NativePatchIdentity>,
}

/// What the planner throws: a `NativePatchPackageError`, or a plain `Error` (payload, asset and target-hash checks, limits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Package(NativePatchPackageError),
    Plain(String),
    /// A pack-index error (D-NP-INDEX-ERROR): a missing or unreadable final pack. It aborts the plan and never goes
    /// through `skip_failed_native_patches`.
    Pack(String),
}

impl PlanError {
    pub fn message(&self) -> &str {
        match self {
            PlanError::Package(error) => &error.message,
            PlanError::Plain(message) | PlanError::Pack(message) => message,
        }
    }
}

impl From<String> for PlanError {
    fn from(message: String) -> Self {
        PlanError::Plain(message)
    }
}

/// `nativePatchIdentity`.
pub fn native_patch_identity(item: &Candidate) -> NativePatchIdentity {
    NativePatchIdentity {
        package_id: package_id(&item.manifest).to_string(),
        package_name: get(&item.manifest, "package").and_then(|package| text(package, "name")).map(str::to_string),
        source_pack_path: Some(item.pack.path.clone()),
        source_mod_name: item.pack.display_name.clone(),
    }
}

/// `PatchSource` of `failurePolicy.ts`: what `skipFailedNativePatches` needs of a package, a discovery candidate or a
/// prepared package of the launch plan.
pub trait PatchSource {
    fn manifest(&self) -> &Json;
    fn identity(&self) -> NativePatchIdentity;
}

impl PatchSource for Candidate {
    fn manifest(&self) -> &Json {
        &self.manifest
    }
    fn identity(&self) -> NativePatchIdentity {
        native_patch_identity(self)
    }
}

impl PatchSource for Arc<PreparedPackage> {
    fn manifest(&self) -> &Json {
        &self.manifest
    }
    fn identity(&self) -> NativePatchIdentity {
        NativePatchIdentity {
            package_id: package_id(&self.manifest).to_string(),
            package_name: get(&self.manifest, "package").and_then(|package| text(package, "name")).map(str::to_string),
            source_pack_path: Some(self.source_pack_path.clone()),
            source_mod_name: self.source_mod_name.clone(),
        }
    }
}

fn policy_of<T: PatchSource>(item: &T) -> Option<&str> {
    text(item.manifest(), "on_failure")
}

/// `skipFailedNativePatches`: removes the implicated packages whose policy is `warn` or `silent` (and the optional ones that
/// require them), reporting each; when nothing implicated may be skipped, or a skipped package is required by one that must
/// not be, the failure is final.
pub fn skip_failed_native_patches<T: PatchSource>(
    packages: Vec<T>,
    package_ids: &[String],
    message: &str,
    on_skipped_package: &mut dyn FnMut(SkippedNotice),
) -> Result<Vec<T>, NativePatchPackageError> {
    let implicated: Vec<&T> = if package_ids.is_empty() { packages.iter().collect() } else { packages.iter().filter(|item| package_ids.iter().any(|id| id == package_id(item.manifest()))).collect() };
    let mut skipped: Vec<(String, String)> = Vec::new();
    for item in &implicated {
        if matches!(policy_of(*item), Some("warn" | "silent")) {
            let id = package_id(item.manifest()).to_string();
            match skipped.iter_mut().find(|(existing, _)| *existing == id) {
                Some(slot) => slot.1 = message.to_string(),
                None => skipped.push((id, message.to_string())),
            }
        }
    }
    if skipped.is_empty() {
        return Err(NativePatchPackageError { message: message.to_string(), package_ids: package_ids.to_vec(), packages: implicated.iter().map(|item| item.identity()).collect() });
    }
    let mut changed = true;
    while changed {
        changed = false;
        for item in &packages {
            let id = package_id(item.manifest());
            if skipped.iter().any(|(skipped_id, _)| skipped_id == id) {
                continue;
            }
            let dependency = array(item.manifest(), "requires").iter().find(|entry| text(entry, "id").is_some_and(|dependency_id| skipped.iter().any(|(skipped_id, _)| skipped_id == dependency_id)));
            let Some(dependency) = dependency else { continue };
            let reason = format!("{id} requires skipped native patch {}@{}", text(dependency, "id").unwrap_or(""), text(dependency, "version").unwrap_or(""));
            if policy_of(item).unwrap_or("abort") == "abort" {
                return Err(NativePatchPackageError { message: reason, package_ids: vec![id.to_string()], packages: vec![item.identity()] });
            }
            skipped.push((id.to_string(), reason));
            changed = true;
        }
    }
    let mut kept = Vec::new();
    for item in packages {
        let id = package_id(item.manifest()).to_string();
        match skipped.iter().find(|(skipped_id, _)| *skipped_id == id) {
            None => kept.push(item),
            Some((_, reason)) => on_skipped_package(SkippedNotice {
                identity: item.identity(),
                policy: policy_of(&item).unwrap_or("").to_string(),
                message: reason.clone(),
            }),
        }
    }
    Ok(kept)
}
