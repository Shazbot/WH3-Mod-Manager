//! Where Protontricks is: the program on `PATH`, else the Flatpak. Shared by the patch helper (`protontricks-launch`)
//! and the asset host of the backend (`protontricks`).

pub const FLATPAK_APP: &str = "com.github.Matoking.protontricks";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protontricks {
    /// The path of the program.
    Native(String),
    /// The path of `flatpak`, with the Protontricks app installed.
    Flatpak(String),
}

pub fn find_protontricks(program: &str, find_executable: impl Fn(&str) -> Option<String>, probe_flatpak: impl Fn(&str) -> bool) -> Option<Protontricks> {
    if let Some(native) = find_executable(program) {
        return Some(Protontricks::Native(native));
    }
    find_executable("flatpak").filter(|flatpak| probe_flatpak(flatpak)).map(Protontricks::Flatpak)
}

/// `run --filesystem=<grant>... --command=<program> com.github.Matoking.protontricks`; the program's arguments follow.
pub fn flatpak_run_args(grants: &[String], program: &str) -> Vec<String> {
    let mut args = vec!["run".to_string()];
    args.extend(grants.iter().map(|grant| format!("--filesystem={grant}")));
    args.extend([format!("--command={program}"), FLATPAK_APP.to_string()]);
    args
}
