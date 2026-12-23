//! The Unix rules. Every delete runs on folders of the test's own; the home folder is a stand-in.
use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

fn n(text: &str) -> Option<String> {
    resolve_absolute(&u(text)).map(|p| super::text(&p))
}

/// A folder on another file system than the temporary directory.
struct Shm(PathBuf);

impl Shm {
    fn new(tag: &str) -> Self {
        let root = Path::new("/dev/shm").join(format!(
            "whmm-mod-files-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Home;

impl Home {
    fn set(path: &Path) -> Self {
        posix::TEST_HOME.with(|home| *home.borrow_mut() = Some(path.to_path_buf()));
        Self
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        posix::TEST_HOME.with(|home| *home.borrow_mut() = None);
    }
}

fn mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn paths_are_resolved_by_name_with_exact_bytes() {
    assert_eq!(n("/Data/./b//../C/").as_deref(), Some("/Data/C"));
    assert_eq!(n("/../../a").as_deref(), Some("/a"));
    assert_eq!(n("//").as_deref(), Some("/"));
    assert_eq!(n("/a\\b/c\\..").as_deref(), Some("/a\\b/c\\.."));
    assert_eq!(n("/Ünï/😀 x").as_deref(), Some("/Ünï/😀 x"));
    for bad in ["", "a/b", "./a", "~/a", "C:\\a", "\\\\s\\h", "/a\0b", "/a\u{FFFD}"] {
        assert_eq!(n(bad), None, "{bad:?}");
    }
    assert_eq!(resolve_absolute(&[b'/' as u16, 0xD800]), None);
    let d = |s: &str| super::text(&dirname(&u(s)));
    let b = |s: &str| super::text(&basename(&u(s)));
    assert_eq!((d("/a/b"), d("/a"), d("/"), d("/a/b/"), d("a"), d("/a\\b")), ("/a".into(), "/".into(), "/".into(), "/a".into(), ".".into(), "/".into()));
    assert_eq!((b("/a/b"), b("/"), b("/a/b/"), b("/a\\b")), ("b".into(), "".into(), "b".into(), "a\\b".into()));
    let r = |base: &str, target: &str| resolve_against(&u(base), &u(target)).map(|p| super::text(&p));
    assert_eq!(r("/g/data", "../ws/a.pack").as_deref(), Some("/g/ws/a.pack"));
    assert_eq!(r("/g/data", "/x//a.pack").as_deref(), Some("/x/a.pack"));
    assert_eq!(r("/g/data", ""), None);
}

#[test]
fn dot_dot_after_a_link_is_refused() {
    let sb = Sandbox::new("dotdot");
    let file = sb.write("game/data/a.pack", "x");
    sb.write("other/deep/keep", "x");
    symlink(sb.p("other/deep"), sb.p("game/data/link")).unwrap();
    // the system reads this as other/a.pack, the names as game/data/a.pack
    let mut args = sb.pack(&file);
    args.path_units = u(&format!("{}/game/data/link/../a.pack", sb.root.display()));
    assert!(remove_user_pack(&args).is_err());
    assert!(file.exists());
    args.path_units = u(&format!("{}/game/data/modding/../a.pack", sb.root.display()));
    assert_removed(remove_user_pack(&args));
    assert!(!file.exists());
}

#[test]
fn names_that_are_not_utf8_are_refused_and_never_altered() {
    let sb = Sandbox::new("utf8");
    // a file whose name really holds the replacement character: the text a lossy conversion would produce
    let lookalike = sb.write("game/data/a\u{FFFD}.pack", "keep");
    let folder = sb.write("ws/content/1142710/7/a\u{FFFD}.pack", "keep");
    let reason_text = "the name is not valid UTF-8, so it is left alone";
    let mut lone = pu(&sb.p("game/data"));
    lone.extend([b'/' as u16, 0xDC80]);
    lone.extend(u(".pack"));
    for units in [pu(&lookalike), lone] {
        assert_eq!(reason(remove_user_pack(&RemoveUserPackArgs { path_units: units.clone(), ..sb.pack(&lookalike) })), reason_text);
        assert_eq!(reason(remove_data_entry(&RemoveDataEntryArgs { path_units: units.clone(), ..sb.data_entry(&lookalike, true) })), reason_text);
        assert_eq!(reason(remove_helper_folder(&RemoveFolderArgs { path_units: units })), reason_text);
    }
    assert_eq!(reason(remove_workshop_folder(&sb.workshop(&folder))), reason_text);
    assert!(lookalike.exists() && folder.exists());
    // every other name arrives exactly
    let odd = sb.write("game/data/Ünï 😀 \\ \n*.pack", "x");
    assert_removed(remove_user_pack(&sb.pack(&odd)));
    assert!(!odd.exists());
}

#[test]
fn comparison_is_case_sensitive() {
    let sb = Sandbox::new("case");
    let lower = sb.write("game/data/a.pack", "x");
    let upper = sb.write("game/data/A.pack", "x");
    let other = sb.write("game/Data/b.pack", "x");
    assert_removed(remove_user_pack(&sb.pack(&lower)));
    assert!(!lower.exists() && upper.exists());
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&other, true))), "the entry is not directly in the data folder");
    assert!(other.exists());
}

#[test]
fn root_home_configured_folders_and_their_parents_are_never_deleted() {
    let sb = Sandbox::new("protected");
    let keep = sb.write("ws/content/1142710/7/inner/keep", "x");
    let mod_path = sb.p("ws/content/1142710/7/a.pack");
    let refusal = "that path is a protected folder";
    // a configured folder inside the Workshop folder
    let mut args = sb.workshop(&mod_path);
    args.roots.custom_mod_folder_units.push(pu(&sb.p("ws/content/1142710/7/inner")));
    assert_eq!(reason(remove_workshop_folder(&args)), refusal);
    // the Workshop folder is the home folder, or holds it
    for home in ["ws/content/1142710/7", "ws/content/1142710/7/inner"] {
        let _home = Home::set(&sb.p(home));
        assert_eq!(reason(remove_workshop_folder(&sb.workshop(&mod_path))), refusal);
    }
    // the same folder under another name: configured through a link that leads into it
    symlink(sb.p("ws/content/1142710/7/inner"), sb.p("linked")).unwrap();
    let mut linked = sb.workshop(&mod_path);
    linked.roots.custom_mod_folder_units.push(pu(&sb.p("linked")));
    let result = reason(remove_workshop_folder(&linked));
    assert!(result.contains("is a protected folder; nothing was deleted"), "{result}");
    assert!(keep.exists());
    // helper folders: whmm_ names only, never one holding a configured folder
    assert_eq!(reason(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&sb.p("ws")) })), "only a whmm_ helper folder can be removed");
    assert_eq!(reason(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&sb.p("game")) })), "only a whmm_ helper folder can be removed");
    sb.write("game/whmm_overwrites/userData/keep", "x");
    let helper = RemoveFolderArgs { path_units: pu(&sb.p("game/whmm_overwrites")) };
    let mut roots = sb.roots();
    roots.protected_folder_units.push(pu(&sb.p("game/whmm_overwrites/userData")));
    assert_eq!(reason(remove_helper_folder_protecting(&helper, Some(&roots))), refusal);
    assert!(sb.p("game/whmm_overwrites/userData/keep").exists());
    assert_removed(remove_workshop_folder(&sb.workshop(&mod_path)));
}

#[test]
fn linked_roots_on_another_file_system_work_and_stay() {
    let sb = Sandbox::new("linked-roots");
    let shm = Shm::new("linked-roots");
    for folder in ["data/modding", "content/7/sub"] {
        fs::create_dir_all(shm.0.join(folder)).unwrap();
    }
    fs::remove_dir_all(sb.p("game/data")).unwrap();
    fs::remove_dir_all(sb.p("ws/content/1142710")).unwrap();
    symlink(shm.0.join("data"), sb.p("game/data")).unwrap();
    symlink(shm.0.join("content"), sb.p("ws/content/1142710")).unwrap();
    for file in ["data/a.pack", "data/modding/m.pack", "content/7/a.pack", "content/7/sub/b"] {
        fs::write(shm.0.join(file), "x").unwrap();
    }
    assert_removed(remove_user_pack(&sb.pack(&sb.p("game/data/a.pack"))));
    assert_removed(remove_data_entry(&sb.data_entry(&sb.p("game/data/modding/m.pack"), true)));
    assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/7/a.pack"))));
    assert!(!shm.0.join("content/7").exists() && !shm.0.join("data/a.pack").exists());
    assert!(shm.0.join("data/modding").is_dir() && sb.p("game/data").is_dir() && sb.p("ws/content/1142710").is_dir());
}

#[test]
fn links_go_as_links_and_their_targets_stay() {
    let sb = Sandbox::new("links");
    let shm = Shm::new("links");
    let target = shm.0.join("real.pack");
    fs::write(&target, "x").unwrap();
    fs::create_dir_all(shm.0.join("folder")).unwrap();
    fs::write(shm.0.join("folder/keep"), "x").unwrap();
    // made the way "copy to data as symbolic link" makes them; one whose target is gone
    let [first, second, gone] = ["game/data/first.pack", "game/data/second.pack", "game/data/gone.pack"].map(|p| sb.p(p));
    crate::mod_file_actions::symlink(&target, &first).unwrap();
    crate::mod_file_actions::symlink(&target, &second).unwrap();
    crate::mod_file_actions::symlink(&sb.p("nowhere.pack"), &gone).unwrap();
    let listed = fs::symlink_metadata(&first).unwrap().len() as f64;
    assert_removed(remove_user_pack(&RemoveUserPackArgs { size: Some(listed), ..sb.pack(&first) }));
    assert_removed(remove_data_entry(&sb.data_entry(&second, false)));
    assert_removed(remove_data_entry(&sb.data_entry(&gone, false)));
    assert!(target.exists() && !exists(&first) && !exists(&second) && !exists(&gone));
    // a link as the Workshop folder, and one inside it
    symlink(shm.0.join("folder"), sb.p("ws/content/1142710/8")).unwrap();
    assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/8/a.pack"))));
    sb.write("ws/content/1142710/9/a.pack", "x");
    symlink(shm.0.join("folder"), sb.p("ws/content/1142710/9/link")).unwrap();
    assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/9/a.pack"))));
    assert!(shm.0.join("folder/keep").exists() && !exists(&sb.p("ws/content/1142710/8")) && !exists(&sb.p("ws/content/1142710/9")));
    // a link as the helper folder
    symlink(shm.0.join("folder"), sb.p("game/whmm_overwrites")).unwrap();
    assert_removed(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&sb.p("game/whmm_overwrites")) }));
    assert!(shm.0.join("folder/keep").exists() && !exists(&sb.p("game/whmm_overwrites")));
}

#[test]
fn the_data_link_of_a_deleted_pack_goes_and_no_other() {
    let sb = Sandbox::new("data-link");
    let data = sb.p("game/data");
    let pack = sb.p("ws/content/1142710/7/a.pack");
    let link = sb.p("game/data/a.pack");
    let refused = DataLinkOutcome::Refused("the link in data points at a different pack");
    // the pack is already gone, as after an unsubscribe
    for target in [pack.clone(), PathBuf::from("../../ws/content/1142710/7/a.pack")] {
        symlink(target, &link).unwrap();
        assert_eq!(link_outcome(&data, &pack), DataLinkOutcome::Removed);
        assert!(!exists(&link));
    }
    for target in [sb.p("ws/content/1142710/8/a.pack"), sb.p("ws/content/1142710/7/A.pack")] {
        symlink(target, &link).unwrap();
        assert_eq!(link_outcome(&data, &pack), refused);
        fs::remove_file(&link).unwrap();
    }
    // a target that is not UTF-8 never equals a lossy form of it
    use std::os::unix::ffi::OsStrExt;
    let raw = std::ffi::OsStr::from_bytes(b"/x\xff/a.pack");
    symlink(raw, &link).unwrap();
    assert_eq!(link_outcome(&data, Path::new("/x\u{FFFD}/a.pack")), DataLinkOutcome::Failed { code: None, message: "the path is not absolute".into() });
    assert!(exists(&link));
}

#[test]
fn special_files_are_refused_as_packs_without_being_opened() {
    let sb = Sandbox::new("special");
    let _socket = std::os::unix::net::UnixListener::bind(sb.p("game/data/s.pack")).unwrap();
    let pipe = sb.p("game/data/p.pack");
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    for path in [sb.p("game/data/s.pack"), pipe] {
        assert_eq!(reason(remove_user_pack(&sb.pack(&path))), "the entry is not a pack file");
        assert_eq!(reason(remove_data_entry(&sb.data_entry(&path, false))), "the entry is not a file or link");
        assert!(exists(&path));
    }
}

#[test]
fn read_only_entries_and_no_permission_is_changed() {
    let sb = Sandbox::new("read-only");
    let pack = sb.write("game/data/a.pack", "x");
    mode(&pack, 0o444);
    assert_removed(remove_user_pack(&sb.pack(&pack)));
    // a read-only folder is refused, whole
    let folder = sb.p("ws/content/1142710/7");
    sb.write("ws/content/1142710/7/a.pack", "x");
    sb.write("ws/content/1142710/7/locked/b", "x");
    mode(&folder.join("locked"), 0o555);
    let result = reason(remove_workshop_folder(&sb.workshop(&folder.join("a.pack"))));
    assert!(result.contains("locked") && result.contains("nothing was deleted"), "{result}");
    assert!(folder.join("a.pack").exists() && folder.join("locked/b").exists());
    assert_eq!(fs::metadata(folder.join("locked")).unwrap().permissions().mode() & 0o777, 0o555);
    mode(&folder.join("locked"), 0o755);
    // a read-only data folder: the error says so and nothing changes
    let kept = sb.write("game/data/k.pack", "x");
    mode(&sb.p("game/data"), 0o555);
    assert_eq!(remove_user_pack(&sb.pack(&kept)).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(kept.exists());
    mode(&sb.p("game/data"), 0o755);
}
