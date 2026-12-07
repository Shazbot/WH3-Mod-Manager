// The Linux sidecar loads `libsteam_api.so` from its own folder (`steamworks/dist/linux64`), like the Windows one
// finds `steam_api64.dll` beside it. Only the binary gets the run path; the library and its tests do not.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
