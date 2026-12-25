pub(crate) mod housekeeping;
pub(crate) mod log_format;
pub(crate) mod pass;
pub(crate) mod report;
pub mod scheduler;
pub mod selection;
pub(crate) mod session_input;
pub(crate) mod store;

#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    let mut commands = scheduler::commands();
    commands.extend(selection::commands());
    commands.extend(report::commands());
    commands.extend(store::commands());
    commands
}
