//! The error and notice shapes of the planner (`NativePatchIdentity`, `NativePatchSkippedPackage`,
//! `NativePatchPackageError` of `failurePolicy.ts` and `manifest.ts`). `skipFailedNativePatches` joins them in step 3.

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
}

impl PlanError {
    pub fn message(&self) -> &str {
        match self {
            PlanError::Package(error) => &error.message,
            PlanError::Plain(message) => message,
        }
    }
}

impl From<String> for PlanError {
    fn from(message: String) -> Self {
        PlanError::Plain(message)
    }
}
