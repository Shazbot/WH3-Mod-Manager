pub(crate) mod background;
mod execute;
mod manifest;
mod plan;
pub(crate) mod progress;
mod stage;
#[cfg(test)]
mod stage_tests;

pub mod fs;

pub use fs::*;
pub(crate) use stage::workshop_staging_stage;

pub fn commands() -> Vec<crate::registry::Command> {
    let mut commands = fs::commands();
    commands.extend(stage::commands());
    commands
}
