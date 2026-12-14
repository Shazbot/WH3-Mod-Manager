//! Node-style fs error text (`ENOENT: no such file or directory, scandir '<path>'`), so messages that reach users
//! through the renderer read the same as before the port (D-LOG-TEXT: other errors keep the OS text).
use std::io;
use std::path::Path;

pub(crate) fn node_fs_error_message(error: &io::Error, syscall: &str, path: &Path) -> String {
    let (code, text) = match error.kind() {
        io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        io::ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        _ => {
            #[cfg(windows)]
            if error.raw_os_error() == Some(267) {
                return format!("ENOTDIR: not a directory, {syscall} '{}'", path.display());
            }
            return error.to_string();
        }
    };
    format!("{code}: {text}, {syscall} '{}'", path.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_codes_and_keeps_other_text() {
        let path = Path::new("/x/y");
        assert_eq!(
            node_fs_error_message(&io::Error::from(io::ErrorKind::NotFound), "scandir", path),
            "ENOENT: no such file or directory, scandir '/x/y'"
        );
        assert_eq!(
            node_fs_error_message(&io::Error::from(io::ErrorKind::PermissionDenied), "open", path),
            "EACCES: permission denied, open '/x/y'"
        );
        assert_eq!(node_fs_error_message(&io::Error::other("boom"), "open", path), "boom");
    }
}
