//! Whether two strings name the same file on disk, by their spelling alone. Not for virtual (in-pack) names.

/// Exact on Linux; separators and case are ignored on Windows. Links and `..` are not followed, so `false` can also mean
/// "not known": use it only where that answer is safe.
pub fn same_physical_path(a: &str, b: &str) -> bool {
    same_on(cfg!(windows), a, b)
}

fn same_on(windows: bool, a: &str, b: &str) -> bool {
    if windows {
        let fold = |path: &str| path.replace('/', "\\").to_lowercase();
        fold(a) == fold(b)
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_ignores_case_and_separators_and_linux_does_not() {
        let (a, b) = ("C:\\Games\\data\\db.pack", "c:/games/DATA/db.pack");
        assert!(same_on(true, a, b));
        assert!(!same_on(false, a, b));
        assert!(!same_on(false, "/games/Data/db.pack", "/games/data/db.pack"));
        assert!(!same_on(false, "/games/a\\b.pack", "/games/a/b.pack"), "a backslash is part of a Linux name");
        assert!(same_on(false, "/games/data/db.pack", "/games/data/db.pack"));
        assert!(!same_on(true, a, "c:/games/data/db2.pack"));
    }
}
