use super::*;
use crate::app::state::test_support::temp_dir;
use whmm_core::vanilla_pack_files_cache::NamesOnlyEntry;

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| item.to_string()).collect()
}

#[test]
fn paths_are_converted_both_ways_and_virtual_paths_are_left_alone() {
    assert_eq!(to_wine("/home/u/a b/x.pack").as_deref(), Some(r"Z:\home\u\a b\x.pack"));
    assert_eq!(from_wine(r"Z:\home\u\a b\x.pack").as_deref(), Some("/home/u/a b/x.pack"));
    assert_eq!(from_wine("z:/home/u").as_deref(), Some("/home/u"));
    for other in [r"variantmeshes\wh_main\x.variantmeshdefinition", "db/land_units_tables", "culture", r"Z:relative"] {
        assert_eq!(to_wine(other), None, "{other}");
        assert_eq!(from_wine(other), None, "{other}");
    }
}

#[test]
fn only_protocol_lines_are_taken_and_their_paths_converted() {
    let (kind, line) = host_line(
        r#"{"type":"check","reportPath":"Z:\\a\\r.txt","findings":[{"path":"variantmeshes\\x.vmd","relatedPaths":["Z:\\a\\m.pack"]}]}"#,
    )
    .unwrap();
    assert_eq!(kind, "check");
    assert_eq!(
        line,
        r#"{"type":"check","reportPath":"/a/r.txt","findings":[{"path":"variantmeshes\\x.vmd","relatedPaths":["/a/m.pack"]}]}"#
    );
    for noise in ["ProtonFixes[1] WARN: skipped", "{not json", "{\"level\":1}", "0.6.0 output=57"] {
        assert_eq!(host_line(noise), None, "{noise}");
    }
    assert!(is_version_line("0.6.0+9e57c82ac81b output=57 scan=2 check=2"));
    assert!(!is_version_line("Proton: start output=1 scan=1"));
    assert!(!is_version_line("fsync: up and running."));
}

#[test]
fn exit_zero_without_the_answer_of_the_verb_is_lost_output() {
    let none: [String; 0] = [];
    assert_eq!(missing_answer(&strings(&["--version"]), &none, ""), Some("version"));
    assert_eq!(missing_answer(&strings(&["--version"]), &none, "0.1 output=1 scan=1"), None);
    assert_eq!(missing_answer(&strings(&["check", "--request", "r"]), &strings(&["result"]), ""), Some("check"));
    assert_eq!(missing_answer(&strings(&["check"]), &strings(&["check"]), ""), None);
    assert_eq!(missing_answer(&strings(&["optimize"]), &none, ""), Some("result"));
    assert_eq!(missing_answer(&strings(&["optimize"]), &strings(&["probe"]), ""), None);
    assert_eq!(missing_answer(&strings(&["optimize"]), &strings(&["error"]), ""), None);
}

#[test]
fn a_failure_message_drops_the_noise_and_ends_with_what_protontricks_said() {
    let stderr = "0024:fixme:ntdll: x\r\npressure-vessel-wrap[1]: W: y\nboom\nprotontricks - wine 1: z\nfsync: up and running.\n";
    let stdout = strings(&["Protontricks installation could not be found!"]);
    assert_eq!(failure_tail(stderr, &stdout), "boom\nProtontricks installation could not be found!");
}

#[test]
fn native_and_flatpak_argv() {
    let command = wine_command(r"Z:\h\WH3AssetHost.exe", &strings(&["optimize", "--request", r"Z:\a's\r.json"]));
    assert_eq!(command, r"exec wine 'Z:\h\WH3AssetHost.exe' 'optimize' '--request' 'Z:\a'\''s\r.json'");
    let (program, args) = invocation(&Protontricks::Native("/usr/bin/protontricks".into()), &strings(&["/x:ro"]), command.clone());
    assert_eq!(program, "/usr/bin/protontricks");
    assert_eq!(args, strings(&["--no-background-wineserver", "-c", &command, "1142710"]));
    let (program, args) = invocation(&Protontricks::Flatpak("/usr/bin/flatpak".into()), &strings(&["/x:ro", "/y:rw"]), command.clone());
    assert_eq!(program, "/usr/bin/flatpak");
    assert_eq!(
        args,
        strings(&[
            "run",
            "--filesystem=/x:ro",
            "--filesystem=/y:rw",
            "--command=protontricks",
            "com.github.Matoking.protontricks",
            "--no-background-wineserver",
            "-c",
            &command,
            "1142710",
        ])
    );
}

#[test]
fn protontricks_is_native_else_flatpak_else_missing() {
    let native = |name: &str| (name == "protontricks").then(|| "/usr/bin/protontricks".to_string());
    assert_eq!(find_protontricks("protontricks", native, |_| false), Some(Protontricks::Native("/usr/bin/protontricks".into())));
    let flatpak = |name: &str| (name == "flatpak").then(|| "/usr/bin/flatpak".to_string());
    assert_eq!(find_protontricks("protontricks", flatpak, |_| true), Some(Protontricks::Flatpak("/usr/bin/flatpak".into())));
    assert_eq!(find_protontricks("protontricks", flatpak, |_| false), None);
    assert_eq!(find_protontricks("protontricks", |_| None, |_| true), None);
}

#[test]
fn grants_cover_the_run_with_writes_only_where_it_writes() {
    let request = Json::parse(
        r#"{"gameDirectory":"/g/data","sourcePackPath":"/s/content/1142710/1/a.pack",
            "consumerPackPaths":["/s/content/1142710/2/b.pack","/mods:x/c.pack","/g/data/d.pack"],
            "outputPackPath":"/app/cache/tmp/o.pack","cacheDirectory":"/app/cache/host","vanillaFileIndexPath":"/app/i.bin"}"#,
    )
    .unwrap();
    let mut grants = Grants::default();
    grants.add_request(&request);
    assert_eq!(
        grants.specs(),
        strings(&["/app:ro", "/app/cache/host:rw", "/app/cache/tmp:rw", "/g/data:ro", r"/mods\:x:ro", "/s/content/1142710:ro"])
    );
}

#[test]
fn the_derived_index_has_wine_pack_paths_and_follows_the_original() {
    let dir = temp_dir("proton-index");
    let original = dir.join("vanilla-pack-files-cache.bin");
    assert_eq!(derived_index(&original), Ok(None));
    let write = |names: &[&str], seconds: u64| {
        let entry = Entry::NamesOnly(NamesOnlyEntry { size: 5.0, last_changed_local: 7.5, packed_file_names: strings(&["db\\a"]) });
        let entries: Vec<_> = names.iter().map(|name| (name.to_string(), entry.clone())).collect();
        let bytes = whmm_core::zstd_codec::compress(&whmm_core::vanilla_pack_files_cache::encode(&entries).unwrap(), 1).unwrap();
        std::fs::write(&original, bytes).unwrap();
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        std::fs::File::options().write(true).open(&original).unwrap().set_modified(time).unwrap();
    };
    let paths = |file: &Path| {
        let cache = VanillaPackFilesCache::open_path(file).unwrap_or_else(|_| panic!("unreadable"));
        cache.records().iter().map(|record| (record.pack_path.clone(), record.size, record.last_changed_local)).collect::<Vec<_>>()
    };
    write(&["/g/data/data.pack"], 1_000);
    let derived = derived_index(&original).unwrap().unwrap();
    assert_eq!(derived, dir.join("vanilla-pack-files-cache.wine.bin"));
    assert_eq!(paths(&derived), vec![(r"Z:\g\data\data.pack".to_string(), 5.0, 7.5)]);
    assert_eq!(paths(&original), vec![("/g/data/data.pack".to_string(), 5.0, 7.5)]);
    write(&["/g/data/data.pack", "/g/data/db.pack"], 2_000);
    derived_index(&original).unwrap();
    assert_eq!(paths(&derived).len(), 2);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
}

#[test]
fn only_a_windows_program_needs_proton() {
    let dir = temp_dir("proton-magic");
    let exe = dir.join("WH3AssetHost.exe");
    std::fs::write(&exe, b"MZ\x90\x00").unwrap();
    assert_eq!(needs_proton(&exe), !cfg!(windows));
    std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    assert!(!needs_proton(&exe));
    assert!(!needs_proton(&dir.join("missing")));
}

#[test]
fn only_initialize_requests_and_wine_paths_in_responses_are_converted() {
    let fields = r#"{"game":"wh3","packPaths":["/g/data/data.pack","/w/1/a.pack"],"outputRoot":"/u/model-previews","vanillaPackFilesCachePath":"/u/missing.bin"}"#;
    assert_eq!(
        serve_request_fields("initialize", fields).unwrap(),
        r#"{"game":"wh3","packPaths":["Z:\\g\\data\\data.pack","Z:\\w\\1\\a.pack"],"outputRoot":"Z:\\u\\model-previews","vanillaPackFilesCachePath":"Z:\\u\\missing.bin"}"#
    );
    // Virtual and relative paths, even one that looks absolute, go through as they are.
    let export = r#"{"assetPath":"variantmeshes\\a.vmd","outputPath":"1\\model.glb","rgbaPath":"/x"}"#;
    assert_eq!(serve_request_fields("exportModel", export).unwrap(), export);

    let reply = r#"{"success":true,"result":{"primaryFile":"Z:\\u\\model-previews\\1\\model.glb","auxiliaryFiles":["Z:\\u\\a.png"],"asset":"variantmeshes\\a.vmd"}}"#;
    assert_eq!(
        serve_response(reply.to_string()),
        r#"{"success":true,"result":{"primaryFile":"/u/model-previews/1/model.glb","auxiliaryFiles":["/u/a.png"],"asset":"variantmeshes\\a.vmd"}}"#
    );
    let untouched = r#"{ "success" : true }"#;
    assert_eq!(serve_response(untouched.to_string()), untouched);
}

#[cfg(unix)]
#[test]
fn a_windows_host_is_served_through_protontricks_and_needs_it() {
    let dir = temp_dir("proton-serve");
    let exe = dir.join("WH3AssetHost.exe");
    std::fs::write(&exe, b"MZ\x90\x00").unwrap();
    let app_data = dir.join("data");
    let connect_file = app_data.join("assetHost/connect-1.json");
    let arguments = |launch: &ServeLaunch| {
        let command = launch.command.as_std();
        let arguments: Vec<_> = command.get_args().map(|argument| argument.to_string_lossy().into_owned()).collect();
        (command.get_program().to_string_lossy().into_owned(), arguments)
    };

    let missing = serve_launch(&exe, &app_data, &connect_file, || None).err().unwrap();
    assert_eq!(missing, "Protontricks was not found.");

    let launch = serve_launch(&exe, &app_data, &connect_file, || Some(Protontricks::Flatpak("flatpak".into()))).unwrap();
    assert!(launch.proton);
    let (program, args) = arguments(&launch);
    assert_eq!(program, "flatpak");
    assert!(args.contains(&"--filesystem=host:ro".to_string()), "{args:?}");
    assert!(args.contains(&format!("--filesystem={}:rw", app_data.display())), "{args:?}");
    let run = &args[args.len() - 2];
    assert!(run.starts_with("exec wine "), "{run}");
    assert!(run.contains("serve") && run.contains("--connect") && run.contains("Z:"), "{run}");
    assert!(!run.contains("--parent-pid"), "{run}");
    assert_eq!(std::fs::read(app_data.join("assetHost/WH3AssetHost.exe")).unwrap(), b"MZ\x90\x00");

    std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    let launch = serve_launch(&exe, &app_data, &connect_file, || panic!("not looked for")).unwrap();
    assert!(!launch.proton);
    let (program, args) = arguments(&launch);
    assert_eq!(program, exe.to_string_lossy());
    assert_eq!(args, ["serve", "--connect", &connect_file.to_string_lossy()]);
}

#[cfg(unix)]
mod launcher {
    //! The run against a fake `protontricks`, which runs the command string in `sh` with a fake `wine` on `PATH`.
    use super::*;
    use crate::asset_host_run::{AssetHostExit, HostEvent};
    use crate::error::CommandError;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    struct Fake {
        dir: PathBuf,
    }

    fn script(path: &Path, body: &str) {
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    impl Fake {
        fn new(tag: &str, wine: &str) -> Self {
            let dir = temp_dir(tag);
            script(&dir.join("protontricks"), r#"echo "ProtonFixes noise"; PATH="${0%/*}:$PATH"; exec /bin/sh -c "$3""#);
            script(&dir.join("wine"), &format!("D=\"${{0%/*}}\"\nprintf '%s\\0' \"$@\" > \"$D/argv\"\n{wine}"));
            std::fs::write(dir.join("WH3AssetHost.exe"), b"MZ").unwrap();
            Self { dir }
        }

        async fn run(&self, args: &[String], cancel: impl std::future::Future<Output = ()> + Send) -> (Result<AssetHostExit, CommandError>, Vec<String>) {
            let lines = Arc::new(Mutex::new(Vec::new()));
            let sink = lines.clone();
            let protontricks = Protontricks::Native(self.dir.join("protontricks").to_string_lossy().into_owned());
            let result = run::run(
                protontricks,
                None,
                &self.dir.join("WH3AssetHost.exe"),
                args,
                true,
                Box::new(move |event| {
                    if let HostEvent::Line(line) = event {
                        sink.lock().unwrap().push(line);
                    }
                }),
                cancel,
            )
            .await;
            let lines = lines.lock().unwrap().clone();
            (result, lines)
        }

        fn argv(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.dir.join("argv")).unwrap();
            text.split_terminator('\0').map(str::to_owned).collect()
        }
    }

    #[tokio::test]
    async fn arguments_reach_wine_unchanged_through_the_shell() {
        let fake = Fake::new("proton-quote", "echo '0.6.0 output=57 scan=2 check=2'; echo 'fsync: up' ");
        let odd = strings(&["--version", r"Z:\a b\it's $HOME `id` ! & ; é中\t\n \\x.pack", "''", ""]);
        let (result, lines) = fake.run(&odd, std::future::pending()).await;
        let exit = result.unwrap();
        assert_eq!(exit.version_text, "0.6.0 output=57 scan=2 check=2");
        assert!(lines.is_empty());
        let mut expected = vec![to_wine(&fake.dir.join("WH3AssetHost.exe").to_string_lossy()).unwrap()];
        expected.extend(odd);
        assert_eq!(fake.argv(), expected);
    }

    #[tokio::test]
    async fn the_request_is_rewritten_parent_pid_dropped_and_answers_converted() {
        let fake = Fake::new(
            "proton-request",
            r#"printf '%s\n' '{"type":"result","outputPackPath":"Z:\\tmp\\out.pack"}' '{"not":"protocol"}'"#,
        );
        let request = fake.dir.join("request.json");
        std::fs::write(&request, r#"{"sourcePackPath":"/m/a.pack","consumerPackPaths":["/m/b.pack"],"outputPackPath":"/tmp/out.pack"}"#).unwrap();
        let args = strings(&["optimize", "--request", &request.to_string_lossy(), "--parent-pid", "42"]);
        let (result, lines) = fake.run(&args, std::future::pending()).await;
        assert_eq!(result.unwrap().code, Some(0));
        assert_eq!(lines, strings(&[r#"{"type":"result","outputPackPath":"/tmp/out.pack"}"#]));
        assert_eq!(fake.argv()[1..], strings(&["optimize", "--request", &to_wine(&request.to_string_lossy()).unwrap()]));
        assert_eq!(
            std::fs::read_to_string(&request).unwrap(),
            r#"{"sourcePackPath":"Z:\\m\\a.pack","consumerPackPaths":["Z:\\m\\b.pack"],"outputPackPath":"Z:\\tmp\\out.pack"}"#
        );
    }

    #[tokio::test]
    async fn lost_output_fails_and_a_failing_exit_passes_through() {
        let fake = Fake::new("proton-lost", "exit 0");
        let (result, _) = fake.run(&strings(&["--version"]), std::future::pending()).await;
        assert!(result.unwrap_err().message.contains("without its version line"));
        let fake = Fake::new("proton-failed", "echo 'no installation'; echo boom >&2; echo '00:fixme:x' >&2; exit 7");
        let (result, _) = fake.run(&strings(&["optimize"]), std::future::pending()).await;
        let exit = result.unwrap();
        assert_eq!((exit.code, exit.stderr_tail.as_str()), (Some(7), "boom\nProtonFixes noise\nno installation"));
        let (result, _) = fake.run(&strings(&["--version"]), std::future::pending()).await;
        assert!(result.unwrap_err().message.contains("no installation"));
    }

    #[tokio::test]
    async fn a_process_left_holding_the_pipes_does_not_hold_the_run() {
        let fake = Fake::new("proton-pipes", "echo '0.6.0 output=57 scan=2'\nsleep 30 &\necho $! > \"$D/child\"");
        let started = std::time::Instant::now();
        let (result, _) = fake.run(&strings(&["--version"]), std::future::pending()).await;
        assert_eq!(result.unwrap().version_text, "0.6.0 output=57 scan=2");
        assert!(started.elapsed() < Duration::from_secs(15));
        let pid: i32 = std::fs::read_to_string(fake.dir.join("child")).unwrap().trim().parse().unwrap();
        #[allow(unsafe_code)]
        // SAFETY: the sleep this test started.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }

    fn alive(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| !stat.contains(") Z "))
    }

    /// A child and a grandchild that ignores SIGINT and SIGTERM, as a host that does not answer it.
    const STUBBORN: &str = "sh -c 'trap \"\" INT TERM; sleep 30' &\necho $! > \"$D/child\"\nwait";

    async fn child_pid(fake: &Fake) -> i32 {
        for _ in 0..500 {
            if let Some(pid) = std::fs::read_to_string(fake.dir.join("child")).ok().and_then(|text| text.trim().parse().ok()) {
                return pid;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the fake host did not start");
    }

    #[tokio::test]
    async fn cancel_and_drop_kill_the_whole_process_group() {
        for drop_future in [false, true] {
            let fake = Fake::new("proton-cancel", STUBBORN);
            let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
            let args = strings(&["--version"]);
            let mut run = Box::pin(fake.run(&args, async {
                let _ = stopped.await;
            }));
            let pid = tokio::select! {
                _ = &mut run => panic!("the run ended"),
                pid = child_pid(&fake) => pid,
            };
            assert!(alive(pid) && run::active_runs() > 0);
            if drop_future {
                drop(run);
            } else {
                stop.send(()).unwrap();
                let (result, _) = run.await;
                assert_eq!(result.unwrap_err().code, crate::error::CANCELLED);
            }
            for _ in 0..200 {
                if !alive(pid) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(!alive(pid), "drop: {drop_future}");
        }
    }
}
