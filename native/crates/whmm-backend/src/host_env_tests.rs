//! Every place that starts a program gives it the user's environment back (`whmm_core::host_env`): the program here
//! is a script that writes down what it got.
use crate::shell_open::{Argv, Proc};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the launcher of the Linux package would have set and recorded. Names of their own, so other tests are not
/// disturbed.
fn bundle_environment() {
    std::env::set_var("WHMM_TEST_BUNDLE_ONLY", "/bundle/lib");
    std::env::set_var("WHMM_HOST_ENV_WHMM_TEST_BUNDLE_ONLY", "-");
    std::env::set_var("WHMM_TEST_CHANGED", "/bundle/lib:/own");
    std::env::set_var("WHMM_HOST_ENV_WHMM_TEST_CHANGED", "=/own");
}

fn script(tag: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = crate::app::state::test_support::temp_dir(tag).join("child.sh");
    std::fs::write(
        &path,
        "#!/bin/sh\nenv > \"$0.tmp\"\nmv \"$0.tmp\" \"$0.env\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn check(site: &str, script: &Path) {
    let file = PathBuf::from(format!("{}.env", script.display()));
    for _ in 0..500 {
        if file.is_file() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let env = std::fs::read_to_string(&file)
        .unwrap_or_else(|error| panic!("{site}: no child environment: {error}"));
    assert!(
        env.lines().any(|line| line == "WHMM_TEST_CHANGED=/own"),
        "{site}: {env}"
    );
    assert!(!env.contains("WHMM_TEST_BUNDLE_ONLY"), "{site}: {env}");
    assert!(!env.contains("WHMM_HOST_ENV_"), "{site}: {env}");
}

#[test]
fn started_programs_get_the_users_environment() {
    bundle_environment();

    let opener = script("env-shell-open");
    let argv = Argv {
        program: "sh",
        args: vec![opener.to_string_lossy().into_owned()],
    };
    crate::shell_open::unix_processes()
        .run_waiting(&argv, Duration::from_secs(10))
        .unwrap();
    check("shell open and reveal", &opener);

    let game = script("env-game");
    crate::launch_io::start_process(&game.to_string_lossy(), &[], game.parent().unwrap(), 2000);
    check("game launch", &game);

    let launcher = script("env-probe");
    crate::app::launcher_available("flatpak", &launcher, Duration::from_secs(10));
    check("Steam launcher probe", &launcher);

    let protontricks = script("env-protontricks");
    whmm_native_patches::helper::host::probe_flatpak_protontricks(&protontricks.to_string_lossy());
    check("protontricks probe", &protontricks);

    let helper = script("env-patch-helper");
    let cwd = helper.parent().unwrap().to_string_lossy().into_owned();
    whmm_native_patches::helper::host::spawn_detached(&helper.to_string_lossy(), &[], &cwd)
        .unwrap()
        .wait()
        .unwrap();
    check("native patch helper", &helper);

    let sidecar = script("env-steam");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        crate::steam_worker::sidecar_command(&sidecar, &[])
            .status()
            .await
            .unwrap();
    });
    check("Steam sidecar", &sidecar);
}
