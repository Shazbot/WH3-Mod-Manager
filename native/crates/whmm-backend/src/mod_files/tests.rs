use super::*;
use std::path::Path;
use std::time::{Duration, SystemTime};

fn u(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn pu(path: &Path) -> Vec<u16> {
    u(&path.to_string_lossy())
}

fn text(p: &[u16]) -> String {
    String::from_utf16_lossy(p)
}

// ---- lexical rules, expected values taken from Node's path.win32 ----

#[cfg(windows)]
#[test]
fn normalisation_matches_node() {
    let n = |s: &str| text(&norm(&u(s)).unwrap());
    assert_eq!(n("C:\\Data\\..\\Game//DATA\\"), "c:\\game\\data");
    assert_eq!(n("C:/a/./b/../c"), "c:\\a\\c");
    assert_eq!(n("C:\\..\\..\\a"), "c:\\a");
    assert_eq!(n("\\\\?\\C:\\X"), "c:\\x");
    assert_eq!(n("\\\\?\\UNC\\Srv\\Share\\A"), "\\\\srv\\share\\a");
    assert_eq!(n("\\\\srv\\share"), "\\\\srv\\share\\");
    assert_eq!(n("\\\\srv\\share\\a\\..\\..\\b"), "\\\\srv\\share\\b");
    assert_eq!(n("C:\\"), "c:\\");
    assert_eq!(n("C:\\AΣ"), "c:\\aς");
    assert_eq!(n("C:\\Σ"), "c:\\σ");
    assert_eq!(n("C:\\İ\\ß"), "c:\\i\u{307}\\ß");
    // lone surrogates survive unchanged
    assert_eq!(norm(&[b'C' as u16, b':' as u16, 0x5C, 0xD800, b'A' as u16]).unwrap(), [b'c' as u16, b':' as u16, 0x5C, 0xD800, b'a' as u16]);
    for relative in ["a\\b", "\\a", "C:a", "", "\\\\srv", "\\\\?\\"] {
        assert!(norm(&u(relative)).is_err(), "{relative} must be refused as relative");
    }
}

#[cfg(windows)]
#[test]
fn dirname_and_basename_match_node() {
    let d = |s: &str| text(&dirname(&u(s)));
    let b = |s: &str| text(&basename(&u(s)));
    assert_eq!(d("C:\\a\\b"), "C:\\a");
    assert_eq!(d("C:\\a"), "C:\\");
    assert_eq!(d("C:\\"), "C:\\");
    assert_eq!(d("C:"), "C:");
    assert_eq!(d("\\\\s\\h\\a"), "\\\\s\\h\\");
    assert_eq!(d("\\\\s\\h"), "\\\\s\\h");
    assert_eq!(d("C:\\a\\b\\"), "C:\\a");
    assert_eq!(d("C:\\a\\b\\\\c\\.."), "C:\\a\\b\\\\c");
    assert_eq!((b("C:\\a\\b"), b("C:\\"), b("\\\\s\\h"), b("C:\\a\\b\\"), b("C:\\a\\b\\\\c\\..")), ("b".into(), "".into(), "h".into(), "b".into(), "..".into()));
}

#[cfg(windows)]
#[test]
fn direct_child_is_exact_never_a_prefix() {
    let c = |parent: &str, child: &str| is_direct_child(&norm(&u(parent)).unwrap(), &norm(&u(child)).unwrap());
    assert!(c("C:\\content", "C:\\content\\123"));
    assert!(c("C:\\", "C:\\x"));
    assert!(c("\\\\srv\\share", "\\\\srv\\share\\x"));
    assert!(c("C:\\CONTENT\\", "c:/content/./123"));
    assert!(!c("C:\\content\\123", "C:\\content\\1234"));
    assert!(!c("C:\\content\\1234", "C:\\content\\123"));
    assert!(!c("C:\\content", "C:\\content"));
    assert!(!c("C:\\content", "C:\\content\\a\\b"));
    assert!(!c("C:\\content", "C:\\content2\\a"));
    assert!(!c("C:\\content", "D:\\content\\a"));
}

// ---- disk fixtures ----

struct Sandbox {
    root: PathBuf,
    links: Vec<PathBuf>,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "whmm-mod-files-{tag}-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos()
        ));
        for folder in ["game/data/modding", "ws/content/1142710", "custom", "other", "userData"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        Self { root, links: Vec::new() }
    }

    fn p(&self, relative: &str) -> PathBuf {
        self.root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR))
    }

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let path = self.p(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn roots(&self) -> DeleteRootsArgs {
        DeleteRootsArgs {
            game_path_units: Some(pu(&self.p("game"))),
            data_folder_units: Some(pu(&self.p("game/data"))),
            content_folder_units: Some(pu(&self.p("ws/content/1142710"))),
            custom_mod_folder_units: vec![pu(&self.p("custom"))],
            protected_folder_units: vec![pu(&self.p("userData"))],
        }
    }

    fn pack(&self, path: &Path) -> RemoveUserPackArgs {
        RemoveUserPackArgs { roots: self.roots(), path_units: pu(path), size: None, last_changed_local: None }
    }

    fn data_entry(&self, path: &Path, allow_modding: bool) -> RemoveDataEntryArgs {
        RemoveDataEntryArgs { roots: self.roots(), path_units: pu(path), allow_modding }
    }

    fn workshop(&self, mod_path: &Path) -> RemoveWorkshopFolderArgs {
        RemoveWorkshopFolderArgs { roots: self.roots(), mod_path_units: pu(mod_path) }
    }

    /// A junction `link` -> `target` (created with `mklink /J`, removed again with a plain `rmdir`).
    #[cfg(windows)]
    fn junction(&mut self, target: &Path, link: &Path) {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        let status = std::process::Command::new("cmd.exe")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
        self.links.push(link.to_path_buf());
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // links first, as links, so the recursive cleanup never leaves the sandbox
        for link in self.links.iter().rev() {
            if fs::symlink_metadata(link).is_ok() {
                #[cfg(windows)]
                {
                    let _ = std::process::Command::new("cmd.exe").arg("/c").arg("rmdir").arg(link).stderr(std::process::Stdio::null()).status();
                }
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn reason(result: io::Result<ModFilesResult>) -> String {
    match result.unwrap() {
        ModFilesResult::Refused { reason } => reason,
        ModFilesResult::Removed => panic!("expected a refusal"),
    }
}

fn assert_removed(result: io::Result<ModFilesResult>) {
    assert_eq!(result.unwrap(), ModFilesResult::Removed);
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

// ---- Delete Mod ----

#[test]
fn user_pack_refusals() {
    let sb = Sandbox::new("pack-refusals");
    let in_data = sb.write("game/data/a.pack", "data");
    // empty path / no data folder / not a pack
    assert_eq!(reason(remove_user_pack(&RemoveUserPackArgs { path_units: vec![], ..sb.pack(&in_data) })), "the mod is not in the current mod list");
    let mut no_data = sb.pack(&in_data);
    no_data.roots.data_folder_units = None;
    assert_eq!(reason(remove_user_pack(&no_data)), "no data folder is configured");
    no_data.roots.data_folder_units = Some(vec![]);
    assert_eq!(reason(remove_user_pack(&no_data)), "no data folder is configured");
    let text_file = sb.write("game/data/a.txt", "x");
    assert_eq!(reason(remove_user_pack(&sb.pack(&text_file))), "only .pack files can be deleted");
    // a configured folder that happens to be named x.pack
    let mut roots_named_pack = sb.pack(&in_data);
    roots_named_pack.roots.custom_mod_folder_units.push(pu(&sb.p("game/data/root.pack")));
    roots_named_pack.path_units = pu(&sb.p("game/data/root.pack"));
    assert_eq!(reason(remove_user_pack(&roots_named_pack)), "that path is a protected folder");
    // outside data and modding: custom folder, a sub folder, a prefix sibling, a nested modding sub folder
    let outside_message = "only packs directly in the data folder or its modding folder can be deleted";
    for relative in ["custom/a.pack", "game/data/sub/a.pack", "game/data2/a.pack", "game/data/modding/sub/a.pack", "game/a.pack"] {
        let file = sb.write(relative, "x");
        assert_eq!(reason(remove_user_pack(&sb.pack(&file))), outside_message, "{relative}");
        assert!(file.exists());
    }
    // gone, or a folder
    assert_eq!(reason(remove_user_pack(&sb.pack(&sb.p("game/data/gone.pack")))), "the pack no longer exists");
    fs::create_dir(sb.p("game/data/folder.pack")).unwrap();
    assert_eq!(reason(remove_user_pack(&sb.pack(&sb.p("game/data/folder.pack")))), "the entry is not a pack file");
    assert!(sb.p("game/data/folder.pack").is_dir() && in_data.exists());
    // relative paths are an error, never a guess against the cwd
    let relative = RemoveUserPackArgs { path_units: u("data\\a.pack"), ..sb.pack(&in_data) };
    assert_eq!(remove_user_pack(&relative).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    let mut relative_root = sb.pack(&in_data);
    relative_root.roots.data_folder_units = Some(u("data"));
    assert_eq!(remove_user_pack(&relative_root).unwrap_err().kind(), io::ErrorKind::InvalidInput);
    assert!(in_data.exists());
}

#[cfg(windows)]
#[test]
fn user_pack_removed_from_data_and_modding_with_lexical_variants() {
    let sb = Sandbox::new("pack-ok");
    let a = sb.write("game/data/a.pack", "x");
    let b = sb.write("game/data/modding/b.PACK", "x");
    let c = sb.write("game/data/c.pack", "x");
    let d = sb.write("game/data/d.pack", "x");
    assert_removed(remove_user_pack(&sb.pack(&a)));
    assert_removed(remove_user_pack(&sb.pack(&b)));
    assert!(!a.exists() && !b.exists());
    // case, forward slashes, repeated separators, `..`, `\\?\`
    let mut variant = sb.pack(&c);
    variant.path_units = u(&format!("{}", sb.p("game/data/c.pack").to_string_lossy().to_uppercase().replace('\\', "//")));
    assert_removed(remove_user_pack(&variant));
    assert!(!c.exists());
    let mut verbatim = sb.pack(&d);
    verbatim.path_units = u(&format!("\\\\?\\{}", sb.p("game/data/x/../d.pack").to_string_lossy()));
    verbatim.roots.data_folder_units = Some(u(&format!("{}\\", sb.p("game/data").to_string_lossy())));
    assert_removed(remove_user_pack(&verbatim));
    assert!(!d.exists());
}

#[test]
fn user_pack_stale_checks_size_and_mtime() {
    let sb = Sandbox::new("pack-stale");
    let file = sb.write("game/data/a.pack", "12345");
    let metadata = fs::metadata(&file).unwrap();
    let mtime = whmm_core::js::node_mtime_ms(metadata.modified().unwrap()).unwrap();
    let stale = "the pack changed since it was listed; rescan and retry";
    let with = |size: Option<f64>, last: Option<f64>| RemoveUserPackArgs { size, last_changed_local: last, ..sb.pack(&file) };
    assert_eq!(reason(remove_user_pack(&with(Some(4.0), Some(mtime)))), stale);
    assert_eq!(reason(remove_user_pack(&with(Some(5.0), Some(mtime + 1.5)))), stale);
    assert_eq!(reason(remove_user_pack(&with(Some(5.0), Some(mtime - 2.0)))), stale);
    assert!(file.exists());
    // a negative size is not compared; the mtime window is +-1 ms
    assert_removed(remove_user_pack(&with(Some(-1.0), Some(mtime + 0.9))));
    assert!(!file.exists());
    let again = sb.write("game/data/a.pack", "12345");
    assert_removed(remove_user_pack(&with(Some(5.0), None)));
    assert!(!again.exists());
}

// ---- Clean data ----

#[test]
fn data_entry_scope_and_refusals() {
    let sb = Sandbox::new("data-entry");
    let in_data = sb.write("game/data/a.pack", "x");
    let in_modding = sb.write("game/data/modding/m.pack", "x");
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&in_modding, false))), "the entry is not directly in the data folder");
    assert!(in_modding.exists());
    assert_removed(remove_data_entry(&sb.data_entry(&in_modding, true)));
    assert_removed(remove_data_entry(&sb.data_entry(&in_data, false)));
    assert!(!in_modding.exists() && !in_data.exists());
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&sb.p("custom/a.pack"), true))), "the entry is not directly in the data folder");
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&sb.p("game/data/a.txt"), true))), "only .pack files can be deleted");
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&sb.p("game/data/gone.pack"), true))), "the entry no longer exists");
    fs::create_dir(sb.p("game/data/folder.pack")).unwrap();
    assert_eq!(reason(remove_data_entry(&sb.data_entry(&sb.p("game/data/folder.pack"), true))), "the entry is not a file or link");
    let mut no_data = sb.data_entry(&in_data, true);
    no_data.roots.data_folder_units = None;
    assert_eq!(reason(remove_data_entry(&no_data)), "no data folder is configured");
    let empty = RemoveDataEntryArgs { path_units: vec![], ..sb.data_entry(&in_data, true) };
    assert_eq!(reason(remove_data_entry(&empty)), "no data folder is configured");
    // modding as a root of its own: a pack named like the modding folder is protected
    let mut as_root = sb.data_entry(&sb.p("game/data/x.pack"), true);
    as_root.roots.protected_folder_units.push(pu(&sb.p("game/data/x.pack")));
    assert_eq!(reason(remove_data_entry(&as_root)), "the entry is not directly in the data folder");
}

// ---- Unsubscribe / force resubscribe ----

#[test]
fn workshop_folder_removed_with_everything_inside() {
    let sb = Sandbox::new("ws-ok");
    sb.write("ws/content/1142710/123/a.pack", "x");
    sb.write("ws/content/1142710/123/sub/deep/b.bin", "x");
    sb.write("ws/content/1142710/1234/keep.pack", "x");
    assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/123/a.pack"))));
    assert!(!sb.p("ws/content/1142710/123").exists());
    // 123 never takes 1234 with it
    assert!(sb.p("ws/content/1142710/1234/keep.pack").exists());
    assert_eq!(reason(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/123/a.pack")))), "the folder no longer exists");
}

#[test]
fn workshop_folder_refusals() {
    let sb = Sandbox::new("ws-refusals");
    sb.write("ws/content/1142710/abc/a.pack", "x");
    sb.write("ws/content/1142710/999/a.pack", "x");
    let mod_in = |relative: &str| sb.workshop(&sb.p(relative));
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/1142710/abc/a.pack"))), "the folder name \"abc\" is not a numeric Workshop id");
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/1142710/a.pack"))), "the mod is not in the current game's content folder");
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/1142710/999/sub/a.pack"))), "the mod is not in the current game's content folder");
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/other/999/a.pack"))), "the mod is not in the current game's content folder");
    assert_eq!(reason(remove_workshop_folder(&mod_in("game/data/a.pack"))), "the mod is not in the current game's content folder");
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/114271099/999/a.pack"))), "the mod is not in the current game's content folder");
    let mut no_content = mod_in("ws/content/1142710/999/a.pack");
    no_content.roots.content_folder_units = None;
    assert_eq!(reason(remove_workshop_folder(&no_content)), "no content folder is configured");
    let no_path = RemoveWorkshopFolderArgs { mod_path_units: vec![], ..mod_in("x") };
    assert_eq!(reason(remove_workshop_folder(&no_path)), "the mod has no path");
    // a numeric entry that is a plain file
    sb.write("ws/content/1142710/555", "file");
    assert_eq!(reason(remove_workshop_folder(&mod_in("ws/content/1142710/555/a.pack"))), "the entry is not a folder");
    // a protected folder that is itself `<content>\<id>`
    let mut protected = mod_in("ws/content/1142710/999/a.pack");
    protected.roots.protected_folder_units.push(pu(&sb.p("ws/content/1142710/999")));
    assert_eq!(reason(remove_workshop_folder(&protected)), "that path is a protected folder");
    assert!(sb.p("ws/content/1142710/abc/a.pack").exists() && sb.p("ws/content/1142710/999/a.pack").exists());
    // a relative mod path is an error
    let relative = RemoveWorkshopFolderArgs { mod_path_units: u("123\\a.pack"), ..mod_in("x") };
    assert_eq!(remove_workshop_folder(&relative).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn drive_roots_and_configured_folders_are_protected() {
    let sb = Sandbox::new("roots");
    let roots = Roots::new(&sb.roots()).unwrap();
    #[cfg(windows)]
    let system_roots = ["C:\\", "\\\\srv\\share"];
    #[cfg(not(windows))]
    let system_roots = ["/"];
    for root in system_roots {
        assert!(roots.is_root_path(&norm(&u(root)).unwrap()), "{root}");
    }
    for protected in [
        norm(&pu(&sb.p("game"))).unwrap(),
        norm(&pu(&sb.p("game/data"))).unwrap(),
        norm(&pu(&sb.p("game/data/modding"))).unwrap(),
        norm(&pu(&sb.p("ws/content/1142710"))).unwrap(),
        norm(&pu(&sb.p("custom"))).unwrap(),
        norm(&pu(&sb.p("userData"))).unwrap(),
    ] {
        assert!(roots.is_root_path(&protected), "{}", text(&protected));
    }
    for other in [sb.p("other"), sb.p("game/data/a.pack"), sb.p("ws/content/1142710/123")] {
        assert!(!roots.is_root_path(&norm(&pu(&other)).unwrap()), "{}", other.display());
    }
}

// ---- helper and upload folders ----

#[test]
fn helper_folder_is_removed_whole_and_left_alone_when_absent_or_a_file() {
    let sb = Sandbox::new("helper");
    sb.write("game/whmm_overwrites/a/b.pack", "x");
    let args = RemoveFolderArgs { path_units: pu(&sb.p("game/whmm_overwrites")) };
    assert_removed(remove_helper_folder(&args));
    assert!(!sb.p("game/whmm_overwrites").exists());
    assert_removed(remove_helper_folder(&args));
    let file = sb.write("game/whmm_file", "x");
    assert_removed(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&file) }));
    assert!(file.exists());
    assert_eq!(remove_helper_folder(&RemoveFolderArgs { path_units: u("whmm_overwrites") }).unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn upload_folder_only_whmm_uploads_digits() {
    let sb = Sandbox::new("upload");
    sb.write("game/data/whmm_uploads_123/a.pack", "x");
    let remove = |relative: &str| remove_upload_folder(&RemoveFolderArgs { path_units: pu(&sb.p(relative)) });
    for refused_name in [
        "game/data/whmm_uploads_",
        "game/data/whmm_uploads_12a",
        "game/data/WHMM_UPLOADS_123",
        "game/data/whmm_uploads_123_",
        "game/data/xwhmm_uploads_123",
        "game/data/whmm_overwrites",
        "game/data",
        "game/data/whmm_uploads_123/sub/..",
        "game/data/whmm_uploads_\u{0663}",
    ] {
        sb.write("game/data/keep/k.pack", "x");
        assert_eq!(reason(remove(refused_name)), "only a whmm_uploads_<id> folder can be reset", "{refused_name}");
    }
    assert!(sb.p("game/data/whmm_uploads_123/a.pack").exists() && sb.p("game/data/keep/k.pack").exists());
    assert_removed(remove("game/data/whmm_uploads_123"));
    assert!(!sb.p("game/data/whmm_uploads_123").exists());
    assert_removed(remove("game/data/whmm_uploads_123"));
    sb.write("game/data/whmm_uploads_7/x.pack", "x");
    assert_removed(remove("game/data/whmm_uploads_7"));
    assert!(!sb.p("game/data/whmm_uploads_7").exists());
}

#[test]
fn a_read_only_file_in_a_removed_folder_is_made_writable_and_removed() {
    let sb = Sandbox::new("readonly");
    let locked = sb.write("ws/content/1142710/123/sub/locked.pack", "x");
    let mut permissions = fs::metadata(&locked).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&locked, permissions).unwrap();
    let top = sb.write("game/data/ro.pack", "x");
    let mut permissions = fs::metadata(&top).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&top, permissions).unwrap();
    assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/123/a.pack"))));
    assert!(!sb.p("ws/content/1142710/123").exists());
    assert_removed(remove_user_pack(&sb.pack(&top)));
    assert!(!top.exists());
}

#[test]
fn node_link_size_strips_the_nt_prefixes_like_libuv() {
    assert_eq!(libuv_target_len(Path::new("C:\\Users\\x\\t")), 12);
    assert_eq!(libuv_target_len(Path::new("\\??\\C:\\Users\\x\\t")), 12);
    assert_eq!(libuv_target_len(Path::new("\\\\?\\C:\\Users\\x\\t")), 12);
    assert_eq!(libuv_target_len(Path::new("\\??\\UNC\\srv\\share\\t")), "\\\\srv\\share\\t".len() as u64);
    assert_eq!(libuv_target_len(Path::new("\\??\\Volume{1234}\\t")), "\\??\\Volume{1234}\\t".len() as u64);
}

#[test]
fn stale_check_against_a_set_modified_time() {
    let sb = Sandbox::new("mtime");
    let file = sb.write("game/data/a.pack", "x");
    let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
    handle.set_modified(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789)).unwrap();
    drop(handle);
    let exact = 1_700_000_000.0 * 1_000.0 + 123_456_789.0 / 1_000_000.0;
    let args = |last: f64| RemoveUserPackArgs { last_changed_local: Some(last), ..sb.pack(&file) };
    assert_eq!(reason(remove_user_pack(&args(exact + 1.001))), "the pack changed since it was listed; rescan and retry");
    assert_removed(remove_user_pack(&args(exact + 0.999)));
}

// ---- Windows links ----

#[cfg(windows)]
mod windows_links {
    use super::*;

    #[test]
    fn a_junction_named_x_pack_goes_as_a_link_and_keeps_its_target() {
        let mut sb = Sandbox::new("junction-pack");
        let target_file = sb.write("other/target/inner.pack", "keep");
        let link = sb.p("game/data/x.pack");
        sb.junction(&sb.p("other/target"), &link);
        assert_removed(remove_user_pack(&sb.pack(&link)));
        assert!(!exists(&link));
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
        // the same through Clean data, and in modding
        let second = sb.p("game/data/modding/y.pack");
        sb.junction(&sb.p("other/target"), &second);
        assert_removed(remove_data_entry(&sb.data_entry(&second, true)));
        assert!(!exists(&second));
        let third = sb.p("game/data/z.pack");
        sb.junction(&sb.p("other/target"), &third);
        assert_removed(remove_data_entry(&sb.data_entry(&third, false)));
        assert!(!exists(&third));
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
    }

    #[test]
    fn a_junction_as_the_workshop_folder_goes_as_a_link() {
        let mut sb = Sandbox::new("junction-ws");
        let target_file = sb.write("other/ws_target/inner.pack", "keep");
        let link = sb.p("ws/content/1142710/123");
        sb.junction(&sb.p("other/ws_target"), &link);
        assert_removed(remove_workshop_folder(&sb.workshop(&link.join("a.pack"))));
        assert!(!exists(&link));
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
        // a junction as the helper folder
        let helper = sb.p("game/whmm_overwrites");
        sb.junction(&sb.p("other/ws_target"), &helper);
        assert_removed(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&helper) }));
        assert!(!exists(&helper));
        let upload = sb.p("game/data/whmm_uploads_9");
        sb.junction(&sb.p("other/ws_target"), &upload);
        assert_removed(remove_upload_folder(&RemoveFolderArgs { path_units: pu(&upload) }));
        assert!(!exists(&upload));
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
    }

    #[test]
    fn a_junction_nested_inside_the_workshop_folder_is_never_walked_into() {
        let mut sb = Sandbox::new("junction-nested");
        let target_file = sb.write("other/nested_target/deep/inner.pack", "keep");
        sb.write("ws/content/1142710/123/a.pack", "x");
        let nested = sb.p("ws/content/1142710/123/sub/link");
        sb.junction(&sb.p("other/nested_target"), &nested);
        assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/123/a.pack"))));
        assert!(!sb.p("ws/content/1142710/123").exists());
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
        // the same walk for the upload folder
        sb.write("game/data/whmm_uploads_5/f.pack", "x");
        let nested = sb.p("game/data/whmm_uploads_5/link");
        sb.junction(&sb.p("other/nested_target"), &nested);
        assert_removed(remove_upload_folder(&RemoveFolderArgs { path_units: pu(&sb.p("game/data/whmm_uploads_5")) }));
        assert!(!sb.p("game/data/whmm_uploads_5").exists());
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
    }

    #[test]
    fn the_data_and_content_folders_may_themselves_be_junctions() {
        let mut sb = Sandbox::new("junction-roots");
        fs::remove_dir_all(sb.p("game/data")).unwrap();
        fs::remove_dir_all(sb.p("ws/content/1142710")).unwrap();
        let real_a = sb.write("other/real_data/a.pack", "x");
        sb.write("other/real_data/modding/m.pack", "x");
        sb.write("other/real_content/123/a.pack", "x");
        sb.junction(&sb.p("other/real_data"), &sb.p("game/data"));
        sb.junction(&sb.p("other/real_content"), &sb.p("ws/content/1142710"));
        assert_removed(remove_user_pack(&sb.pack(&sb.p("game/data/a.pack"))));
        assert!(!real_a.exists());
        assert_removed(remove_data_entry(&sb.data_entry(&sb.p("game/data/modding/m.pack"), true)));
        assert!(!sb.p("other/real_data/modding/m.pack").exists());
        assert_removed(remove_workshop_folder(&sb.workshop(&sb.p("ws/content/1142710/123/a.pack"))));
        assert!(!sb.p("other/real_content/123").exists());
        // the roots themselves are still there
        assert!(sb.p("other/real_data").is_dir() && sb.p("other/real_content").is_dir());
        assert!(exists(&sb.p("game/data")) && exists(&sb.p("ws/content/1142710")));
    }

    // ---- a reparse point that is not a name surrogate: tag 0x80001234 only, inside the sandbox ----

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut u8, disposition: u32, flags: u32, template: isize) -> isize;
        fn DeviceIoControl(handle: isize, code: u32, input: *const u8, input_len: u32, output: *mut u8, output_len: u32, returned: *mut u32, overlapped: *mut u8) -> i32;
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    /// Marks an existing, empty file or folder with tag 0x80001234. `Err` when the OS refuses.
    fn set_odd_reparse_tag(path: &Path) -> Result<(), String> {
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const OPEN_EXISTING: u32 = 3;
        const BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
        let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
        wide.push(0);
        let mut buffer = Vec::new();
        buffer.extend_from_slice(&0x8000_1234u32.to_le_bytes());
        buffer.extend_from_slice(&4u16.to_le_bytes());
        buffer.extend_from_slice(&0u16.to_le_bytes());
        buffer.extend_from_slice(&[1, 2, 3, 4]);
        unsafe {
            let handle = CreateFileW(wide.as_ptr(), GENERIC_WRITE, 7, std::ptr::null_mut(), OPEN_EXISTING, BACKUP_SEMANTICS | OPEN_REPARSE_POINT, 0);
            if handle == -1 {
                return Err(format!("open failed: {}", io::Error::last_os_error()));
            }
            let mut returned = 0u32;
            let ok = DeviceIoControl(handle, FSCTL_SET_REPARSE_POINT, buffer.as_ptr(), buffer.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
            let error = io::Error::last_os_error();
            CloseHandle(handle as *mut std::ffi::c_void);
            if ok == 0 {
                return Err(format!("FSCTL_SET_REPARSE_POINT failed: {error}"));
            }
        }
        Ok(())
    }

    #[test]
    fn a_non_surrogate_reparse_point_is_a_link_for_every_command() {
        let sb = Sandbox::new("odd-tag");
        // a file named x.pack, and a data entry, a workshop folder, a nested entry, an upload folder
        let file = sb.write("game/data/x.pack", "");
        let entry = sb.write("game/data/e.pack", "");
        for path in [&file, &entry] {
            if let Err(why) = set_odd_reparse_tag(path) {
                eprintln!("skipping: cannot create a tag 0x80001234 reparse point here ({why})");
                return;
            }
        }
        let tagged_file = fs::symlink_metadata(&file).unwrap();
        assert_eq!(kind_of(&tagged_file), Kind::Link { dir: false });
        assert_removed(remove_user_pack(&sb.pack(&file)));
        assert!(!exists(&file));
        assert_removed(remove_data_entry(&sb.data_entry(&entry, false)));
        assert!(!exists(&entry));

        let workshop = sb.p("ws/content/1142710/123");
        fs::create_dir_all(&workshop).unwrap();
        set_odd_reparse_tag(&workshop).unwrap();
        assert_eq!(kind_of(&fs::symlink_metadata(&workshop).unwrap()), Kind::Link { dir: true });
        assert_removed(remove_workshop_folder(&sb.workshop(&workshop.join("a.pack"))));
        assert!(!exists(&workshop));

        // nested: an empty tagged folder inside a folder that is walked
        let outer = sb.p("game/data/whmm_uploads_3");
        fs::create_dir_all(outer.join("tagged")).unwrap();
        fs::write(outer.join("f.pack"), "x").unwrap();
        set_odd_reparse_tag(&outer.join("tagged")).unwrap();
        assert_removed(remove_upload_folder(&RemoveFolderArgs { path_units: pu(&outer) }));
        assert!(!exists(&outer));
        // and as the helper folder itself
        let helper = sb.p("game/whmm_overwrites");
        fs::create_dir_all(&helper).unwrap();
        set_odd_reparse_tag(&helper).unwrap();
        assert_removed(remove_helper_folder(&RemoveFolderArgs { path_units: pu(&helper) }));
        assert!(!exists(&helper));
    }
}

// ---- the synchronous data link removal (S11-3) ----

fn link_outcome(data: &Path, deleted: &Path) -> DataLinkOutcome {
    remove_data_link_pointing_at(&pu(data), &pu(deleted))
}

#[test]
fn data_link_missing_name_and_plain_file_are_refused() {
    let sb = Sandbox::new("dl-plain");
    let pack = sb.write("ws/content/1142710/123/a.pack", "x");
    let data = sb.p("game/data");
    assert_eq!(link_outcome(&data, &pack), DataLinkOutcome::Refused("no link of that name in data"));
    let plain = sb.write("game/data/a.pack", "keep");
    assert_eq!(link_outcome(&data, &pack), DataLinkOutcome::Refused("no link of that name in data"));
    assert_eq!(fs::read_to_string(plain).unwrap(), "keep");
}

#[test]
fn data_link_relative_data_folder_fails_without_touching_anything() {
    let sb = Sandbox::new("dl-rel");
    let pack = sb.write("ws/a.pack", "x");
    assert!(matches!(remove_data_link_pointing_at(&u("data"), &pu(&pack)), DataLinkOutcome::Failed { .. }));
}

#[cfg(windows)]
mod data_links {
    use super::*;
    use std::os::windows::fs::symlink_file;

    /// File symlinks need the symlink privilege or developer mode; `None` means the machine cannot create one.
    fn file_link(target: &Path, link: &Path) -> Option<()> {
        symlink_file(target, link).ok()
    }

    #[test]
    fn a_file_link_to_the_pack_is_removed_and_the_pack_stays() {
        let sb = Sandbox::new("dl-file");
        let pack = sb.write("ws/content/1142710/123/a.pack", "mod");
        let link = sb.p("game/data/a.pack");
        if file_link(&pack, &link).is_none() {
            eprintln!("skipped: cannot create file symlinks here");
            return;
        }
        assert_eq!(link_outcome(&sb.p("game/data"), &pack), DataLinkOutcome::Removed);
        assert!(!exists(&link));
        assert_eq!(fs::read_to_string(&pack).unwrap(), "mod");
    }

    #[test]
    fn the_comparison_is_case_and_form_insensitive_and_follows_relative_targets() {
        let sb = Sandbox::new("dl-forms");
        let pack = sb.write("ws/content/1142710/123/a.pack", "mod");
        let data = sb.p("game/data");
        // a relative target is resolved against the data folder
        let relative = Path::new("..\\..\\ws\\content\\1142710\\123\\a.pack");
        let link = sb.p("game/data/a.pack");
        if file_link(relative, &link).is_none() {
            eprintln!("skipped: cannot create file symlinks here");
            return;
        }
        assert_eq!(link_outcome(&data, &pack), DataLinkOutcome::Removed);
        // a `\\?\` target (what the OS stores for an absolute symlink) with other letter case and forward slashes
        let verbatim = format!("\\\\?\\{}", pack.to_string_lossy().to_uppercase().replace('\\', "/"));
        assert!(file_link(Path::new(&verbatim), &link).is_some());
        assert_eq!(link_outcome(&data, &PathBuf::from(pack.to_string_lossy().to_lowercase())), DataLinkOutcome::Removed);
        assert!(!exists(&link));
    }

    #[test]
    fn a_link_to_another_pack_is_refused_and_kept() {
        let sb = Sandbox::new("dl-other");
        let pack = sb.write("ws/content/1142710/123/a.pack", "mod");
        let other = sb.write("ws/content/1142710/456/a.pack", "other");
        let link = sb.p("game/data/a.pack");
        if file_link(&other, &link).is_none() {
            eprintln!("skipped: cannot create file symlinks here");
            return;
        }
        assert_eq!(link_outcome(&sb.p("game/data"), &pack), DataLinkOutcome::Refused("the link in data points at a different pack"));
        assert!(exists(&link));
        assert_eq!(link_outcome(&sb.p("game/data"), &other), DataLinkOutcome::Removed);
        assert!(!exists(&link));
    }

    #[test]
    fn a_junction_pointing_at_the_deleted_folder_is_removed_as_a_link() {
        let mut sb = Sandbox::new("dl-junction");
        let target = sb.p("ws/content/1142710/123/b.pack");
        fs::create_dir_all(&target).unwrap();
        sb.write("ws/content/1142710/123/b.pack/inner.txt", "keep");
        let link = sb.p("game/data/b.pack");
        sb.junction(&target, &link);
        assert_eq!(link_outcome(&sb.p("game/data"), &target), DataLinkOutcome::Removed);
        assert!(!exists(&link));
        assert_eq!(fs::read_to_string(target.join("inner.txt")).unwrap(), "keep");
        // and a junction at another folder is refused
        let elsewhere = sb.p("other/c.pack");
        fs::create_dir_all(&elsewhere).unwrap();
        let second = sb.p("game/data/c.pack");
        sb.junction(&elsewhere, &second);
        assert_eq!(link_outcome(&sb.p("game/data"), &target.with_file_name("c.pack")), DataLinkOutcome::Refused("the link in data points at a different pack"));
        assert!(exists(&second));
    }
}

#[cfg(windows)]
#[test]
fn resolve_against_matches_node_resolve() {
    let r = |base: &str, target: &str| resolve_against(&u(base), &u(target)).map(|p| text(&p));
    assert_eq!(r("C:\\g\\data", "..\\x\\a.pack").as_deref(), Some("C:\\g\\x\\a.pack"));
    assert_eq!(r("C:\\g\\data", "D:\\x").as_deref(), Some("D:\\x"));
    assert_eq!(r("C:\\g\\data", "\\x").as_deref(), Some("C:\\x"));
    assert_eq!(r("C:\\g\\data", "c:y").as_deref(), Some("C:\\g\\data\\y"));
    assert_eq!(r("C:\\g\\data", "D:y"), None);
    assert_eq!(r("C:\\g\\data", "").as_deref(), Some("C:\\g\\data"));
    assert_eq!(r("\\\\s\\h\\data", "\\x").as_deref(), Some("\\\\s\\h\\x"));
}

#[cfg(not(windows))]
mod unix;

#[test]
fn a_file_link_as_a_pack_goes_as_a_link_and_keeps_its_target() {
    let sb = Sandbox::new("pack-file-link");
    let target = sb.write("custom/real.pack", "real");
    let link = sb.p("game/data/real.pack");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link);
    if made.is_err() {
        eprintln!("file symlinks need privilege: skipped");
        return;
    }
    assert_removed(remove_user_pack(&sb.pack(&link)));
    assert!(!exists(&link));
    assert_eq!(fs::read_to_string(&target).unwrap(), "real");
}
