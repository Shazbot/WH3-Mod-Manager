use serde::{Deserialize, Serialize};

/// Receives every event a command emits. `payload_json` is the serialised payload; the sink forwards it unchanged.
pub trait EventSink: Send + Sync {
    fn emit(&self, name: &str, payload_json: String);
}

/// Sink that drops everything.
pub struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _name: &str, _payload_json: String) {}
}

/// A typed event: a payload struct plus its wire name. Register new events in `events::all_events`.
pub trait BackendEvent: Serialize + specta::Type {
    const NAME: &'static str;
}

/// Pilot event of `dev_ticker`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DevTick {
    pub request_id: Option<String>,
    pub n: u32,
}

impl BackendEvent for DevTick {
    const NAME: &'static str = "dev_tick";
}

/// Byte progress from a streamed Workshop staging copy. The request id scopes both event delivery and cancellation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopStagingCopyProgress {
    pub request_id: Option<String>,
    #[specta(type = f64)]
    pub bytes_copied: u64,
    #[specta(type = f64)]
    pub total_bytes: u64,
}
impl BackendEvent for WorkshopStagingCopyProgress {
    const NAME: &'static str = "workshop_staging_copy_progress";
}

/// Type description of one event, for the bindings.
pub struct EventInfo {
    pub name: &'static str,
    pub define: fn(&mut specta::Types) -> specta::datatype::DataType,
}

fn info<E: BackendEvent>() -> EventInfo {
    EventInfo {
        name: E::NAME,
        define: |types| types.define::<E>(),
    }
}

/// Every event the backend can emit.
pub fn all_events() -> Vec<EventInfo> {
    vec![
        info::<DevTick>(),
        info::<crate::flows::FlowsLaunchProgress>(),
        info::<WorkshopStagingCopyProgress>(),
        info::<crate::compat::CompatProgress>(),
        info::<crate::search::GlobalSearchProgressEvent>(),
        info::<crate::search::GlobalSearchResultsEvent>(),
        info::<crate::db_clone::DbCloneProgress>(),
        info::<crate::native_patches::NativePatchesSkipped>(),
        info::<crate::native_patches::NativePatchesAttempt>(),
    ]
}
