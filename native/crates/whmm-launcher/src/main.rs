//! `wh3mm` of the Linux package (docs/NATIVE.md, "Tauri package for Linux"): starts `wh3mm-app` beside it with the
//! bundled libraries, tries safer settings when a start fails before the main page is ready, and explains a failure
//! without needing GTK or WebKit. It links neither.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod update;

#[cfg(target_os = "linux")]
fn main() {
    linux::run();
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This launcher is part of the Linux package only.");
    std::process::exit(1);
}
