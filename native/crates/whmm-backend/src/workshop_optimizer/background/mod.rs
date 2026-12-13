pub(crate) mod housekeeping;
pub(crate) mod log_format;
pub(crate) mod pass;
pub(crate) mod report;
pub(crate) mod scheduler;
pub(crate) mod selection;
pub(crate) mod session_input;
pub(crate) mod store;

use crate::registry::Command;
pub(crate) fn commands() -> Vec<Command> {
    let mut commands = scheduler::commands();
    commands.extend(selection::commands());
    commands.extend(report::commands());
    commands.extend(store::commands());
    commands.extend(session_input::commands());
    commands
}
