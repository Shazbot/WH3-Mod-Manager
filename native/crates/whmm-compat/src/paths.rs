//! Packed file path helpers (`src/utility/packFileHelpers.ts`).
use whmm_core::db::{DbVersion, Schema};

/// The folder the game reads DB tables from.
pub const LIVE_DB_ROOT: &str = "db";

pub struct DbTablePath<'a> {
    pub db_name: &'a str,
    pub subname: &'a str,
}

/// `parseLiveDBTablePath`: `db\<table>\<subname>` with a non-empty table and subname.
pub fn parse_live_db_table_path(name: &str) -> Option<DbTablePath<'_>> {
    let rest = name.strip_prefix(LIVE_DB_ROOT)?.strip_prefix('\\')?;
    let separator = rest.find('\\')?;
    if separator < 1 {
        return None;
    }
    let db_name = &rest[..separator];
    let subname = &rest[separator + 1..];
    if db_name.is_empty() || subname.is_empty() {
        return None;
    }
    Some(DbTablePath { db_name, subname })
}

/// `nodePath.basename` for Windows style paths (both separators).
pub fn pack_name_from_path(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).to_string()
}

/// `getDBVersionByTableName` for a non-loc table: the file's version, else version 0, else the newest version;
/// a file version newer than the chosen schema selects nothing.
pub fn get_db_version<'a>(schema: &'a Schema, db_name: &str, file_version: Option<i32>) -> Option<&'a DbVersion> {
    let versions = schema.versions(db_name)?;
    let found = versions
        .iter()
        .find(|v| Some(v.version) == file_version)
        .or_else(|| versions.iter().find(|v| v.version == 0))
        .or_else(|| versions.first())?;
    if let Some(file_version) = file_version {
        if found.version < file_version {
            return None;
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_paths() {
        let p = parse_live_db_table_path("db\\units_tables\\data__").unwrap();
        assert_eq!((p.db_name, p.subname), ("units_tables", "data__"));
        let nested = parse_live_db_table_path("db\\units_tables\\a\\b").unwrap();
        assert_eq!(nested.subname, "a\\b");
        assert!(parse_live_db_table_path("db\\units_tables\\").is_none());
        assert!(parse_live_db_table_path("db\\\\x").is_none());
        assert!(parse_live_db_table_path("db\\units_tables").is_none());
        assert!(parse_live_db_table_path("unusedtables\\units_tables\\x").is_none());
        assert!(parse_live_db_table_path("dbx\\units_tables\\x").is_none());
    }

    #[test]
    fn names() {
        assert_eq!(pack_name_from_path("K:\\a\\b\\mod.pack"), "mod.pack");
        assert_eq!(pack_name_from_path("/x/y/mod.pack"), "mod.pack");
        assert_eq!(pack_name_from_path("mod.pack"), "mod.pack");
    }
}
