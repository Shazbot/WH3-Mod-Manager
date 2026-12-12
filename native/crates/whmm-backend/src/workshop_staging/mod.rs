pub(crate) mod background;
mod execute;
mod manifest;
mod plan;
pub(crate) mod progress;
mod stage;

pub mod fs;

pub use fs::*;

pub fn commands() -> Vec<crate::registry::Command> {
    let mut commands = fs::commands();
    commands.extend(stage::commands());
    commands
}
