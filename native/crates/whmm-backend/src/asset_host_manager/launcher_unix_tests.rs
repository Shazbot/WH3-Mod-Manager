//! The real launcher with a shell script as the host: it is not a Windows program, so it is started directly.
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "whmm-launcher-{}",
            whmm_native_patches::helper::host::random_uuid()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    /// `$3` is the connect file; `connect` opens fd 3 and sends the token.
    fn host(&self, body: &str) -> PathBuf {
        let path = self.0.join("host");
        let script = format!(
            "#!/bin/bash\nconnect() {{\n  port=$(sed 's/.*\"port\":\\([0-9]*\\).*/\\1/' \"$3\")\n  \
             token=$(sed 's/.*\"token\":\"\\([0-9a-f]*\\)\".*/\\1/' \"$3\")\n  \
             exec 3<>/dev/tcp/127.0.0.1/$port\n  printf %s \"$token\" >&3\n}}\n{body}\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn launch(&self, body: &str) -> Arc<dyn HostSession> {
        let launcher = RealLauncher {
            registry: Default::default(),
        };
        launcher
            .launch(LaunchParams {
                executable: self.host(body),
                parent_pid: std::process::id(),
                app_data: Some(self.0.clone()),
                session_id: "s1".to_string(),
                on_decision: Arc::new(|_| {}),
            })
            .unwrap()
    }

    fn connect_files(&self) -> usize {
        std::fs::read_dir(self.0.join("assetHost")).map_or(0, |entries| entries.count())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn until(what: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("timed out");
}

#[tokio::test]
async fn a_host_connects_and_its_exit_ends_the_session() {
    let folder = Folder::new();
    let host = folder.launch("connect \"$@\"\nsleep 0.3");

    host.start().await.unwrap();

    assert_eq!(folder.connect_files(), 0);
    assert!(host.pid().is_some());
    until(|| !host.is_connected()).await;
    assert!(host
        .request("hello", "{}", Duration::from_secs(1))
        .await
        .is_err());
}

#[tokio::test]
async fn dispose_while_connecting_stops_the_host_and_removes_the_connect_file() {
    let folder = Folder::new();
    let host = folder.launch("sleep 30");
    let start = tokio::spawn(host.start());
    until(|| folder.connect_files() == 1).await;

    host.dispose();

    let error = tokio::time::timeout(Duration::from_secs(10), start)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.message, disposed_error().message);
    until(|| folder.connect_files() == 0).await;
}

#[tokio::test]
async fn a_host_that_ends_without_connecting_fails_the_start() {
    let folder = Folder::new();
    let host = folder.launch("echo broken >&2\nexit 3");

    let error = host.start().await.unwrap_err();

    assert!(error.message.contains("broken"), "{}", error.message);
    until(|| folder.connect_files() == 0).await;
}

/// Start, hello, initialize (with a vanilla index, as the app sends it), catalog, one model and one animation export, and stop, against a real host under a real
/// Protontricks. It reads the game packs; everything written goes into `WHMM_PROTON_WORK`.
///
/// ```text
/// WHMM_PROTON_HOST=<WH3AssetHost.exe> WHMM_PROTON_GAME=<game folder> WHMM_PROTON_WORK=<empty folder> \
/// [WHMM_PROTON_ASSET=<virtual path>] cargo test -p whmm-backend proton_real_serve -- --ignored --nocapture
/// ```
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs Protontricks and the game"]
async fn proton_real_serve() {
    use serde_json::{json, Value};

    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let work = PathBuf::from(env("WHMM_PROTON_WORK"));
    let data = PathBuf::from(env("WHMM_PROTON_GAME")).join("data");
    let asset = std::env::var("WHMM_PROTON_ASSET").unwrap_or_else(|_| {
        r"variantmeshes\variantmeshdefinitions\emp_ch_karl.variantmeshdefinition".to_string()
    });
    let packs: Vec<String> = std::fs::read_to_string(data.join("manifest.txt"))
        .unwrap()
        .lines()
        .filter_map(|line| line.split('\t').next())
        .filter(|name| name.ends_with(".pack"))
        .map(|name| data.join(name).to_string_lossy().into_owned())
        .filter(|path| Path::new(path).is_file())
        .collect();
    let ensured = crate::vanilla_pack_files_store::vanilla_pack_files_cache_ensure(
        crate::CommandContext::for_test(),
        crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureArgs {
            game: "wh3".to_string(),
            data_folder: data.to_string_lossy().into_owned(),
            pack_names: packs.iter().map(|pack| pack.rsplit('/').next().unwrap().to_string()).collect(),
            pack_paths: None,
            user_data_path: work.to_string_lossy().into_owned(),
            generation: 0,
        },
    )
    .await
    .unwrap();
    println!("vanilla index: {}", ensured.status);
    let index = work.join("vanilla-pack-files-cache.bin");
    assert!(index.is_file());
    let output = work.join("model-previews");
    std::fs::create_dir_all(&output).unwrap();

    let launcher = RealLauncher {
        registry: Default::default(),
    };
    let host = launcher
        .launch(LaunchParams {
            executable: PathBuf::from(env("WHMM_PROTON_HOST")),
            parent_pid: std::process::id(),
            app_data: Some(work.clone()),
            session_id: "real".to_string(),
            on_decision: Arc::new(|payload| panic!("unexpected decision: {payload}")),
        })
        .unwrap();
    let started = std::time::Instant::now();
    host.start().await.unwrap();
    println!("connected after {:?}", started.elapsed());

    let call = |command: &'static str, fields: Value| {
        let reply = host.request(command, &fields.to_string(), Duration::from_secs(600));
        async move {
            let started = std::time::Instant::now();
            let reply: Value = serde_json::from_str(&reply.await.unwrap()).unwrap();
            println!("{command} after {:?}", started.elapsed());
            assert_eq!(reply["success"], true, "{command}: {reply}");
            reply["result"].clone()
        }
    };
    call("hello", json!({})).await;
    call(
        "initialize",
        json!({ "packPaths": packs, "outputRoot": output, "vanillaPackFilesCachePath": index }),
    )
    .await;
    let catalog = call("getAnimationCatalog", json!({ "assetPath": asset })).await;
    let animations: Vec<Value> = catalog["animations"]
        .as_array()
        .unwrap()
        .iter()
        .take(5)
        .cloned()
        .collect();
    assert!(!animations.is_empty(), "{catalog}");
    let exported = |result: &Value| {
        let file = result["primaryFile"]
            .as_str()
            .unwrap_or_else(|| panic!("no primary file: {result}"));
        assert!(file.starts_with(output.to_str().unwrap()), "{file}");
        assert!(std::fs::metadata(file).unwrap().len() > 0, "{file}");
        println!("{file}");
    };
    let model = json!({ "assetPath": asset, "outputPath": r"1\model.glb", "ddsTextures": true, "animationSelections": [] });
    exported(&call("exportModel", model).await);
    let clips = json!({ "assetPath": asset, "outputPath": r"2\animations.glb", "animationSelections": animations });
    exported(&call("exportAnimations", clips).await);

    host.dispose();
    let stopping = std::time::Instant::now();
    until(|| crate::asset_host_proton::active_runs() == 0).await;
    println!(
        "stopped after {:?}; still running: {:?}",
        stopping.elapsed(),
        host_processes()
    );
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(host_processes().is_empty(), "{:?}", host_processes());
}

/// Every process started for this run: its command line names the host and a connect file.
fn host_processes() -> Vec<String> {
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .bytes()
                .all(|byte| byte.is_ascii_digit())
        })
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .map(|line| String::from_utf8_lossy(&line).replace('\0', " "))
        .filter(|line| {
            line.contains("WH3AssetHost.exe")
                && line.contains("assetHost")
                && line.contains("connect-")
        })
        .collect()
}
