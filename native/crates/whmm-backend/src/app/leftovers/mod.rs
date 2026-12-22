//! The files the Electron app left in the install folder: its updater only adds and overwrites. The Tauri app removes
//! exactly the files of `electron_files.txt` that are still unchanged (docs/NATIVE.md, "Electron leftovers").
#[cfg(windows)]
mod clean;
#[cfg(all(test, windows))]
mod tests;

impl crate::app::AppApi<'_> {
    /// Removes what Electron left beside the running program. Only for a packaged release Tauri app; does nothing for
    /// another program or an installation without the Electron app. Blocking.
    pub fn remove_electron_leftovers(&self) {
        #[cfg(windows)]
        {
            let Some(folder) = std::env::current_exe().ok().and_then(|exe| clean::install_folder(&exe)) else {
                return;
            };
            // No update starts while files are being removed, and none are removed while one is in progress.
            let Some(_hold) = crate::app::update::hold(&self.state().update) else {
                log::info!("Electron leftovers: an update is in progress, trying again at the next start");
                return;
            };
            clean::run_logged(&folder);
        }
    }
}
