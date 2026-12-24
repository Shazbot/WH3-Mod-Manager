//! The version resource and manifest of `whmm-cli.exe`.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=whmm-cli.manifest");
    #[cfg(windows)]
    windows_resource();
}

#[cfg(windows)]
fn windows_resource() {
    // The version numbers and `ProductVersion` come from the package.
    tauri_winres::WindowsResource::new()
        .set("CompanyName", "Tibor Ilić")
        .set("FileDescription", "WH3 Mod Manager command line tools")
        .set("InternalName", "whmm-cli")
        .set("LegalCopyright", "Copyright (c) Tibor Ilić")
        .set("OriginalFilename", "whmm-cli.exe")
        .set("ProductName", "WH3 Mod Manager")
        .set_manifest(include_str!("whmm-cli.manifest"))
        .compile()
        .expect("could not compile the version resource of whmm-cli.exe");
}
