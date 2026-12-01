//! Pack routing of DB Clone: `getVanillaPackPathsForDBTable` and the Windows path rules of `nodePath.join` and
//! `nodePath.relative`.
use whmm_core::vanilla_pack_index::packs_under_prefix;

use crate::backend::Shared;
use crate::vanilla_pack_cache::index_reader;

/// `toDBTablePrefix`.
pub(crate) fn to_db_table_prefix(table: &str) -> String {
    if !table.starts_with("db\\") {
        return format!("db\\{table}\\");
    }
    if table.split('\\').count() == 2 { format!("{table}\\") } else { table.to_string() }
}

fn looks_like_windows(path: &str) -> bool {
    cfg!(windows) || path.contains('\\') || path.as_bytes().get(1) == Some(&b':')
}

/// `path.win32.normalize`: separators become `\`, `.` and empty segments go, `..` pops a segment (and stops at the
/// root), a trailing separator stays.
fn normalize_windows(path: &str) -> String {
    let text = path.replace('/', "\\");
    let (root, rest) = if let Some(unc) = text.strip_prefix("\\\\").filter(|rest| !rest.starts_with('\\')) {
        // \\server\share\ keeps its two leading segments.
        let mut parts = unc.splitn(3, '\\');
        let server = parts.next().unwrap_or("");
        match parts.next() {
            Some(share) if !share.is_empty() => (format!("\\\\{server}\\{share}\\"), parts.next().unwrap_or("").to_string()),
            _ => (format!("\\\\{server}\\"), String::new()),
        }
    } else if text.as_bytes().get(1) == Some(&b':') && text.as_bytes()[0].is_ascii_alphabetic() {
        let after = &text[2..];
        match after.strip_prefix('\\') {
            Some(rest) => (format!("{}\\", &text[..2]), rest.to_string()),
            None => (text[..2].to_string(), after.to_string()),
        }
    } else if let Some(rest) = text.strip_prefix('\\') {
        ("\\".to_string(), rest.to_string())
    } else {
        (String::new(), text.clone())
    };
    let absolute = root.ends_with('\\');
    let mut segments: Vec<&str> = Vec::new();
    for segment in rest.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                if segments.last().is_some_and(|last| *last != "..") {
                    segments.pop();
                } else if !absolute {
                    segments.push("..");
                }
            }
            other => segments.push(other),
        }
    }
    let mut out = format!("{root}{}", segments.join("\\"));
    if out.is_empty() {
        return ".".to_string();
    }
    if text.ends_with('\\') && !segments.is_empty() {
        out.push('\\');
    }
    out
}

/// `nodePath.join(base, name)` of the app's platform (Windows), so exact-string dedupe of the joined paths matches.
/// A POSIX-looking base on another platform is joined with `/`.
pub(crate) fn join_path(base: &str, name: &str) -> String {
    if looks_like_windows(base) {
        return normalize_windows(&format!("{base}\\{name}"));
    }
    format!("{}/{name}", base.trim_end_matches('/'))
}

/// `nodePath.relative(a, b) == ""` on Windows: the same path after normalisation, ignoring case.
pub(crate) fn same_path(a: &str, b: &str) -> bool {
    let key = |path: &str| normalize_windows(path).trim_end_matches('\\').to_lowercase();
    if looks_like_windows(a) || looks_like_windows(b) {
        return key(a) == key(b);
    }
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// `getVanillaPackPathsForDBTable`: the vanilla packs of the data folder that win a file of the table. The data
/// folder's `db.pack` when there is no usable vanilla index.
pub(crate) fn vanilla_pack_paths(
    shared: &Shared,
    data_folder: Option<&str>,
    db_pack_name: &str,
    vanilla_pack_index_path: Option<&str>,
    table: &str,
) -> Vec<String> {
    let Some(data_folder) = data_folder else { return Vec::new() };
    let fallback = vec![join_path(data_folder, db_pack_name)];
    let Some(index_path) = vanilla_pack_index_path else { return fallback };
    let Ok(index) = index_reader(&shared.caches, index_path) else { return fallback };
    packs_under_prefix(&index, &to_db_table_prefix(table)).into_iter().map(|name| join_path(data_folder, name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_matches_node_path_join_on_windows() {
        assert_eq!(join_path("C:\\Games\\data", "db.pack"), "C:\\Games\\data\\db.pack");
        assert_eq!(join_path("C:\\Games\\data\\", "db.pack"), "C:\\Games\\data\\db.pack");
        assert_eq!(join_path("C:/Games//data", "./a/../db.pack"), "C:\\Games\\data\\db.pack");
        assert_eq!(join_path("C:\\", "db.pack"), "C:\\db.pack");
        assert_eq!(join_path("C:\\a", "..\\..\\..\\x.pack"), "C:\\x.pack");
        assert_eq!(join_path("\\\\server\\share\\data", "x.pack"), "\\\\server\\share\\data\\x.pack");
        assert_eq!(join_path("..\\data", "x.pack"), "..\\data\\x.pack");
    }

    #[test]
    fn relative_is_empty_for_the_same_path_in_any_spelling() {
        assert!(same_path("C:\\Games\\data\\db.pack", "c:/games/DATA//db.pack"));
        assert!(same_path("C:\\Games\\data\\", "C:\\Games\\data"));
        assert!(!same_path("C:\\Games\\data\\db.pack", "C:\\Games\\data\\db2.pack"));
    }

    #[test]
    fn table_prefix_rules() {
        assert_eq!(to_db_table_prefix("units_tables"), "db\\units_tables\\");
        assert_eq!(to_db_table_prefix("db\\units_tables"), "db\\units_tables\\");
        assert_eq!(to_db_table_prefix("db\\units_tables\\data__"), "db\\units_tables\\data__");
    }

    /// The routing the retired TypeScript `getVanillaPackNamesForDBTable` test pinned: only the pack that wins files
    /// under the table's prefix, no match by longer table names, and an index that lacks the table gives no pack
    /// at all (not the db pack fallback).
    #[test]
    fn index_routing_picks_only_the_winning_packs_of_the_table() {
        use crate::db_clone::execute_tests::index_bytes;
        let dir = crate::packs::tests::temp_dir("routing-index");
        let index = dir.join("index.bin");
        std::fs::write(&index, index_bytes(&[
            ("db\\main_units_tables\\data__", 0),
            ("db\\shared_tables\\data__", 1),
            ("db\\dlc_units_tables\\data__", 1),
            ("db\\main_units_tables_extra\\data__", 1),
            ("text\\db\\local.loc", 2),
        ], &["db.pack", "dlc.pack", "local.pack"])).unwrap();
        let index = index.to_string_lossy().into_owned();
        let backend = crate::packs::tests::backend();
        let paths = |table: &str| vanilla_pack_paths(&backend.shared, Some("C:\\game\\data"), "db.pack", Some(&index), table);
        assert_eq!(paths("main_units_tables"), ["C:\\game\\data\\db.pack"]);
        assert_eq!(paths("db\\main_units_tables"), ["C:\\game\\data\\db.pack"]);
        assert_eq!(paths("dlc_units_tables"), ["C:\\game\\data\\dlc.pack"]);
        assert_eq!(paths("shared_tables"), ["C:\\game\\data\\dlc.pack"]);
        assert!(paths("missing_tables").is_empty());
        // No index file: the data folder's db pack; no data folder: nothing.
        assert_eq!(vanilla_pack_paths(&backend.shared, Some("C:\\game\\data"), "db.pack", None, "missing_tables"), ["C:\\game\\data\\db.pack"]);
        assert!(vanilla_pack_paths(&backend.shared, None, "db.pack", Some(&index), "shared_tables").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
