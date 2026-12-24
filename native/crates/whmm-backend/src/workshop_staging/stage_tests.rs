//! `workshop_staging_stage` from the arguments down to the game folder, on temporary folders (the behaviour
//! `workshopModStaging.node.test.ts` checked on the TypeScript reference). The optimizer paths are in
//! `app/launch_staging_tests.rs` and `fs.rs`.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};

use crate::events::{EventSink, NullSink};

const DESTINATION: &str = "whmm_copied_mods";
const MANIFEST: &str = ".whmm-staging-manifest.json";

struct World {
    root: PathBuf,
    game: PathBuf,
    workshop: PathBuf,
}

impl World {
    fn new(tag: &str) -> Self {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "whmm-stage-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let (game, workshop) = (root.join("game"), root.join("workshop"));
        for folder in [&game, &workshop] {
            std::fs::create_dir_all(folder).unwrap();
        }
        Self {
            root,
            game,
            workshop,
        }
    }

    fn source(&self, name: &str, contents: &[u8]) -> PathBuf {
        let path = self.workshop.join(name);
        std::fs::write(&path, contents).unwrap();
        set_time(&path, 1_704_164_645_000);
        path
    }

    fn staged(&self, name: &str) -> PathBuf {
        self.game.join(DESTINATION).join(name)
    }

    fn manifest(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.staged(MANIFEST)).unwrap()).unwrap()
    }

    /// The reply of one staging run; `extra` adds or replaces arguments.
    async fn stage(&self, mods: &[&Path], extra: Value) -> Value {
        self.stage_with(Arc::new(NullSink), mods, extra).await
    }

    async fn stage_with(&self, sink: Arc<dyn EventSink>, mods: &[&Path], extra: Value) -> Value {
        let backend = crate::Backend::new("test", sink);
        self.call(&backend, mods, extra).await
    }

    async fn call(&self, backend: &crate::Backend, mods: &[&Path], extra: Value) -> Value {
        let mods: Vec<Value> = mods
            .iter()
            .map(|path| json!({ "name": path.file_name().unwrap().to_string_lossy(), "path": path, "isEnabled": true }))
            .collect();
        let mut args = json!({ "gameFolder": self.game, "dataFolder": self.root.join("data"), "mode": "copy", "mods": mods });
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        let reply = backend
            .call("workshop_staging_stage", &args.to_string(), Some("stage"))
            .await
            .unwrap();
        serde_json::from_str(&reply).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn set_time(path: &Path, unix_ms: u64) {
    let time = SystemTime::UNIX_EPOCH + Duration::from_millis(unix_ms);
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

fn actions(reply: &Value) -> Vec<&str> {
    reply["entries"]
        .as_array()
        .unwrap_or_else(|| panic!("{reply}"))
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect()
}

fn warnings(reply: &Value) -> Vec<&str> {
    reply["compressionWarnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap())
        .collect()
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .unwrap()
        .file_type()
        .is_symlink()
}

fn temporaries(folder: &Path) -> Vec<String> {
    std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect()
}

fn can_link(world: &World) -> bool {
    let (target, link) = (
        world.source("probe-target", b"x"),
        world.root.join("probe-link"),
    );
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link);
    if made.is_err() {
        eprintln!("file symlinks need privilege: skipped");
    }
    made.is_ok()
}

#[tokio::test]
async fn a_copy_keeps_the_time_is_reused_unchanged_and_copied_again_when_the_source_changes() {
    let world = World::new("incremental");
    let source = world.source("alpha.pack", b"alpha");
    let first = world.stage(&[&source], json!({})).await;
    assert_eq!(
        (actions(&first), first["requiredBytes"].as_f64()),
        (vec!["copy"], Some(5.0))
    );
    let staged = world.staged("alpha.pack");
    assert_eq!(std::fs::read(&staged).unwrap(), b"alpha");
    assert_eq!(modified(&staged), modified(&source));

    let second = world.stage(&[&source], json!({})).await;
    assert_eq!(
        (actions(&second), second["requiredBytes"].as_f64()),
        (vec!["unchanged"], Some(0.0))
    );
    assert_eq!(second["changedEntries"], json!([]));

    std::fs::write(&source, b"alpha-updated").unwrap();
    let third = world.stage(&[&source], json!({})).await;
    assert_eq!(
        (actions(&third), third["requiredBytes"].as_f64()),
        (vec!["copy"], Some(13.0))
    );
    assert_eq!(std::fs::read(&staged).unwrap(), b"alpha-updated");
}

#[tokio::test]
async fn a_folder_without_a_manifest_is_reused_only_by_plain_copies_of_the_same_fingerprint() {
    let world = World::new("legacy");
    let source = world.source("alpha.pack", b"alpha");
    std::fs::create_dir_all(world.game.join(DESTINATION)).unwrap();
    std::fs::copy(&source, world.staged("alpha.pack")).unwrap();
    set_time(&world.staged("alpha.pack"), 1_704_164_645_000);
    let plain = world.stage(&[&source], json!({})).await;
    assert_eq!(
        (actions(&plain), plain["requiredBytes"].as_f64()),
        (vec!["unchanged"], Some(0.0))
    );
    std::fs::remove_file(world.staged(MANIFEST)).unwrap();
    let compressed = world
        .stage(&[&source], json!({ "compressMods": true }))
        .await;
    assert_eq!(actions(&compressed), ["copy"]);
    assert_eq!(std::fs::read(&source).unwrap(), b"alpha");
}

#[tokio::test]
async fn the_manifest_has_stable_bytes_and_a_bad_one_is_refreshed_with_a_warning() {
    let world = World::new("manifest");
    let source = world.source("alpha.pack", b"alpha");
    world.stage(&[&source], json!({})).await;
    let source_json = serde_json::to_string(&source.to_string_lossy()).unwrap();
    let expected = format!(
        r#"{{
  "version": 1,
  "policy": {{
    "id": "workshop-mod-staging-v2",
    "mode": "copy",
    "compressMods": false,
    "includeRigidModelV2": false
  }},
  "entries": {{
    "alpha.pack": {{
      "name": "alpha.pack",
      "sourcePath": {source_json},
      "sourceFingerprint": {{
        "size": 5,
        "mtimeMs": 1704164645000
      }},
      "destinationFingerprint": {{
        "size": 5,
        "mtimeMs": 1704164645000
      }},
      "compressed": false,
      "compressionStatus": "notRequested"
    }}
  }}
}}
"#
    );
    assert_eq!(
        std::fs::read_to_string(world.staged(MANIFEST)).unwrap(),
        expected
    );

    let invalid = world.staged(MANIFEST);
    for broken in [r#"{"broken":true}"#, "not json"] {
        std::fs::write(&invalid, broken).unwrap();
        let reply = world.stage(&[&source], json!({})).await;
        assert_eq!(actions(&reply), ["copy"]);
        assert!(
            warnings(&reply)
                .iter()
                .any(|w| w.starts_with("Ignoring ") && w.contains(&*invalid.to_string_lossy())),
            "{reply}"
        );
        assert_eq!(
            world.manifest()["entries"]["alpha.pack"]["compressed"],
            json!(false)
        );
    }

    // A manifest that cannot be replaced is a warning; the pack is staged and no temporary file stays.
    std::fs::remove_file(&invalid).unwrap();
    std::fs::create_dir(&invalid).unwrap();
    std::fs::write(&source, b"alpha-updated").unwrap();
    let reply = world.stage(&[&source], json!({})).await;
    let prefix = format!(
        "Unable to persist Workshop staging manifest {}: ",
        invalid.to_string_lossy()
    );
    assert!(
        warnings(&reply).iter().any(|w| w.starts_with(&prefix)),
        "{reply}"
    );
    assert_eq!(
        std::fs::read(world.staged("alpha.pack")).unwrap(),
        b"alpha-updated"
    );
    assert_eq!(
        temporaries(&world.game.join(DESTINATION)),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn compression_changes_only_the_staged_copy_is_reused_and_is_undone_when_switched_off() {
    let world = World::new("compress");
    let source = world.workshop.join("alpha.pack");
    let entry = PackWriteEntry::buffer(
        "variantmeshes\\fixture.variantmeshdefinition",
        "<VARIANT_MESH />\n".repeat(4000).into_bytes(),
        false,
    );
    let metadata = PackWriteMetadata {
        game: PackGame::from_id("wh3").unwrap(),
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [255, 255, 255, 127],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    write_raw_pack(&source.to_string_lossy(), &[entry], &metadata).unwrap();
    let original = std::fs::read(&source).unwrap();
    let on = json!({ "compressMods": true, "includeRigidModelV2": true });

    let first = world.stage(&[&source], on.clone()).await;
    assert_eq!(
        first["compressionResults"][0]["status"], "compressed",
        "{first}"
    );
    assert_eq!(first["compressionResults"][0]["compressedFileCount"], 1);
    assert_eq!(warnings(&first), Vec::<&str>::new());
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(std::fs::read(world.staged("alpha.pack")).unwrap().len() < original.len());
    let manifest = world.manifest();
    assert_eq!(manifest["policy"]["compressMods"], json!(true));
    assert_eq!(manifest["policy"]["includeRigidModelV2"], json!(true));
    assert_eq!(
        manifest["entries"]["alpha.pack"]["compressionStatus"],
        "compressed"
    );

    let second = world.stage(&[&source], on).await;
    assert_eq!(
        (actions(&second), &second["compressionResults"]),
        (vec!["unchanged"], &json!([]))
    );

    let off = world.stage(&[&source], json!({})).await;
    assert_eq!(actions(&off), ["copy"]);
    assert_eq!(std::fs::read(world.staged("alpha.pack")).unwrap(), original);
    assert_eq!(
        world.manifest()["entries"]["alpha.pack"]["compressionStatus"],
        "notRequested"
    );
}

#[tokio::test]
async fn a_failed_compression_keeps_the_plain_copy_warns_and_is_tried_again() {
    let world = World::new("compress-fail");
    let source = world.source("alpha.pack", b"alpha");
    for _ in 0..2 {
        let reply = world
            .stage(&[&source], json!({ "compressMods": true }))
            .await;
        assert_eq!(actions(&reply), ["copy"]);
        assert_eq!(
            reply["compressionResults"][0]["status"], "failed",
            "{reply}"
        );
        assert!(
            warnings(&reply)
                .iter()
                .any(|w| w.starts_with("alpha.pack: ")),
            "{reply}"
        );
        assert_eq!(std::fs::read(&source).unwrap(), b"alpha");
        assert_eq!(std::fs::read(world.staged("alpha.pack")).unwrap(), b"alpha");
    }
}

#[tokio::test]
async fn only_enabled_mods_without_a_data_pack_are_staged_and_stale_packs_are_pruned() {
    let world = World::new("prune");
    let enabled = world.source("enabled.pack", b"enabled");
    let collision = world.source("collision.pack", b"collision");
    let destination = world.game.join(DESTINATION);
    std::fs::create_dir_all(&destination).unwrap();
    std::fs::write(destination.join("disabled.pack"), b"disabled").unwrap();
    std::fs::write(destination.join("notes.txt"), b"keep").unwrap();
    let reply = world
        .stage(
            &[&enabled, &collision],
            json!({ "realDataPackNames": ["COLLISION.PACK"] }),
        )
        .await;
    assert_eq!(reply["stagedModNames"], json!(["enabled.pack"]));
    assert_eq!(
        reply["staleOutputPaths"],
        json!([destination.join("disabled.pack")])
    );
    assert!(reply["reclaimableBytes"].as_f64().unwrap() > 0.0);
    assert!(
        !destination.join("collision.pack").exists() && !destination.join("disabled.pack").exists()
    );
    assert_eq!(
        std::fs::read(destination.join("notes.txt")).unwrap(),
        b"keep"
    );

    // With no enabled mod at all the outputs still go, and nothing else.
    let reply = world
        .stage(
            &[],
            json!({ "mods": [{ "name": "enabled.pack", "path": enabled, "isEnabled": false }] }),
        )
        .await;
    assert_eq!(reply["stagedModNames"], json!([]));
    assert!(!destination.join("enabled.pack").exists() && destination.join("notes.txt").exists());
    assert!(enabled.is_file());
}

/// A file of `size` bytes that takes no space.
fn sparse(path: &Path, size: u64) {
    let file = std::fs::File::create(path).unwrap();
    #[cfg(windows)]
    {
        let marked = std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(path)
            .output()
            .unwrap();
        assert!(marked.status.success(), "{marked:?}");
    }
    file.set_len(size).unwrap();
}

#[tokio::test]
async fn missing_space_fails_before_anything_is_created_or_removed() {
    let world = World::new("space");
    let free = crate::mod_file_actions::free_bytes(&world.game).unwrap();
    let source = world.workshop.join("huge.pack");
    sparse(&source, free + (4 << 30));
    let reply = world.stage(&[&source], json!({})).await;
    assert_eq!(reply["code"], "INSUFFICIENT_SPACE", "{reply}");
    assert_eq!(
        reply["requiredBytes"].as_f64(),
        Some((free + (4 << 30)) as f64)
    );
    assert!(!world.game.join(DESTINATION).exists());

    // A rebuild does not empty the folder when the reclaimed space is still too little.
    std::fs::create_dir_all(world.game.join(DESTINATION)).unwrap();
    std::fs::write(world.staged("cached.pack"), b"x").unwrap();
    let reply = world
        .stage(&[&source], json!({ "recreateDestination": true }))
        .await;
    assert_eq!(reply["code"], "INSUFFICIENT_SPACE", "{reply}");
    assert_eq!(std::fs::read(world.staged("cached.pack")).unwrap(), b"x");
}

#[tokio::test]
async fn a_rebuild_copies_again_counting_the_space_it_reclaims() {
    let world = World::new("rebuild");
    let source = world.source("alpha.pack", b"alpha");
    world.stage(&[&source], json!({})).await;
    std::fs::write(world.staged("stale.pack"), b"stale").unwrap();
    let reply = world
        .stage(&[&source], json!({ "recreateDestination": true }))
        .await;
    assert_eq!(
        (actions(&reply), reply["requiredBytes"].as_f64()),
        (vec!["copy"], Some(5.0))
    );
    assert!(
        reply["reclaimableBytes"].as_f64().unwrap() >= 10.0,
        "{reply}"
    );
    assert!(!world.staged("stale.pack").exists());
    assert_eq!(std::fs::read(world.staged("alpha.pack")).unwrap(), b"alpha");
}

#[tokio::test]
async fn a_missing_source_or_unavailable_links_fail_without_a_staging_folder() {
    let world = World::new("errors");
    let reply = world
        .stage(&[&world.workshop.join("missing.pack")], json!({}))
        .await;
    assert_eq!(reply["code"], "STAGING_FAILED", "{reply}");
    if cfg!(windows) {
        let source = world.source("alpha.pack", b"alpha");
        let reply = world
            .stage(
                &[&source],
                json!({ "mode": "symlink", "canCreateSymbolicLinks": false }),
            )
            .await;
        assert_eq!(reply["code"], "SYMLINK_UNAVAILABLE", "{reply}");
    }
    assert!(!world.game.join(DESTINATION).exists());
}

#[tokio::test]
async fn links_are_repaired_turned_back_into_copies_and_never_compressed() {
    let world = World::new("links");
    if !can_link(&world) {
        return;
    }
    let source = world.source("alpha.pack", b"alpha");
    let other = world.source("other.pack", b"other");
    let link = json!({ "mode": "symlink", "compressMods": true });
    let first = world.stage(&[&source], link.clone()).await;
    let staged = world.staged("alpha.pack");
    assert!(is_link(&staged), "{first}");
    assert_eq!(std::fs::read_link(&staged).unwrap(), source);
    assert!(warnings(&first)
        .contains(&"Workshop mod compression is only available with \"copy mod files\" staging."));
    assert_eq!(first["compressionResults"], json!([]));
    assert_eq!(
        actions(&world.stage(&[&source], link.clone()).await),
        ["unchanged"]
    );

    std::fs::remove_file(&staged).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&other, &staged).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, &staged).unwrap();
    assert_eq!(actions(&world.stage(&[&source], link).await), ["symlink"]);
    assert_eq!(std::fs::read_link(&staged).unwrap(), source);

    assert_eq!(actions(&world.stage(&[&source], json!({})).await), ["copy"]);
    assert!(!is_link(&staged));
    assert_eq!(std::fs::read(&staged).unwrap(), b"alpha");
    assert_eq!(
        (
            std::fs::read(&source).unwrap(),
            std::fs::read(&other).unwrap()
        ),
        (b"alpha".to_vec(), b"other".to_vec())
    );
}

/// Cancels the run when the first mod is checkpointed.
#[derive(Default)]
struct CancelAfterFirst {
    backend: Mutex<Option<crate::Backend>>,
    phases: Mutex<Vec<String>>,
}

impl EventSink for CancelAfterFirst {
    fn emit(&self, name: &str, payload: String) {
        if name != "workshop_staging_progress" {
            return;
        }
        let phase = serde_json::from_str::<Value>(&payload).unwrap()["phase"]
            .as_str()
            .unwrap()
            .to_owned();
        if phase == "checkpointing" {
            if let Some(backend) = self.backend.lock().unwrap().as_ref() {
                backend.cancel("stage");
            }
        }
        self.phases.lock().unwrap().push(phase);
    }
}

#[tokio::test]
async fn a_cancel_between_two_mods_keeps_the_first_and_its_manifest_entry() {
    let world = World::new("cancel");
    let alpha = world.source("alpha.pack", b"alpha");
    let beta = world.source("beta.pack", b"beta");
    let sink = Arc::new(CancelAfterFirst::default());
    let backend = crate::Backend::new("test", sink.clone());
    *sink.backend.lock().unwrap() = Some(backend.clone());
    let reply = world.call(&backend, &[&alpha, &beta], json!({})).await;
    assert_eq!(reply["code"], "CANCELED", "{reply}");
    assert_eq!(std::fs::read(world.staged("alpha.pack")).unwrap(), b"alpha");
    assert!(!world.staged("beta.pack").exists());
    let manifest = world.manifest();
    assert_eq!(
        manifest["entries"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["alpha.pack"]
    );
    assert_eq!(
        temporaries(&world.game.join(DESTINATION)),
        Vec::<String>::new()
    );
    assert!(sink
        .phases
        .lock()
        .unwrap()
        .iter()
        .any(|phase| phase == "canceled"));
    *sink.backend.lock().unwrap() = None;
}
