//! Unpacks the update zip into the staging folder. Nothing may leave it.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub(crate) struct UnpackLimits {
    pub(crate) entries: usize,
    pub(crate) bytes: u64,
}

fn reserved_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") {
        return true;
    }
    let Some(number) = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")) else {
        return false;
    };
    let mut digits = number.chars();
    matches!(
        (digits.next(), digits.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    )
}

/// The path components of an entry name; `\` separates like `/`.
pub(crate) fn entry_components(name: &str) -> Result<Vec<&str>, String> {
    let bad = || format!("The update archive has an unsafe entry: {name:?}");
    let trimmed = name.strip_suffix(['/', '\\']).unwrap_or(name);
    let components: Vec<&str> = trimmed.split(['/', '\\']).collect();
    for component in &components {
        if component.is_empty()
            || *component == "."
            || *component == ".."
            || component.ends_with(['.', ' '])
            || component.chars().any(|c| c < ' ' || "<>:\"|?*".contains(c))
            || reserved_name(component)
        {
            return Err(bad());
        }
    }
    Ok(components)
}

/// Unpacks `zip` into the new folder `staging` and returns the number of unpacked bytes.
pub(crate) fn unpack(zip: &Path, staging: &Path, limits: UnpackLimits) -> Result<u64, String> {
    let broken = |e: &dyn std::fmt::Display| format!("The update archive cannot be read: {e}");
    let file = fs::File::open(zip).map_err(|e| broken(&e))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| broken(&e))?;
    if archive.has_duplicate_names() {
        return Err("The update archive names a file twice".to_owned());
    }
    if archive.len() > limits.entries {
        return Err("The update archive has too many entries".to_owned());
    }

    // Every name is checked before anything is written.
    let mut names: HashMap<String, bool> = HashMap::new();
    let mut entries: Vec<(PathBuf, bool, Option<u32>)> = Vec::new();
    let mut declared = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|e| broken(&e))?;
        let name = entry.name().map_err(|e| broken(&e))?.into_owned();
        let is_dir = entry.is_dir() || name.ends_with('\\');
        let is_link = entry.is_symlink() || entry.external_attributes() & 0x400 != 0;
        if is_link {
            return Err(format!("The update archive contains a link: {name:?}"));
        }
        // Sockets, pipes and device files; the type is 0 where the archive was made without Unix permissions.
        if !matches!(entry.unix_mode().unwrap_or(0) & 0o170000, 0 | 0o040000 | 0o100000) {
            return Err(format!("The update archive contains a special file: {name:?}"));
        }
        let components = entry_components(&name)?;
        declared = declared.saturating_add(entry.size());
        if declared > limits.bytes {
            return Err("The update archive unpacks to too much data".to_owned());
        }
        if names.insert(components.join("/").to_lowercase(), is_dir).is_some() {
            return Err(format!("The update archive names a file twice: {name:?}"));
        }
        entries.push((components.iter().collect(), is_dir, entry.unix_mode()));
    }
    let mut parents = HashSet::new();
    for name in names.keys() {
        let mut end = name.len();
        while let Some(slash) = name[..end].rfind('/') {
            parents.insert(&name[..slash]);
            end = slash;
        }
    }
    if parents.iter().any(|parent| names.get(*parent) == Some(&false)) {
        return Err("The update archive uses one name for a file and a folder".to_owned());
    }

    fs::create_dir(staging).map_err(|e| e.to_string())?;
    let mut total = 0u64;
    let mut buffer = vec![0u8; 256 * 1024];
    for (index, (relative, is_dir, mode)) in entries.iter().enumerate() {
        let target = staging.join(relative);
        if *is_dir {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut entry = archive.by_index(index).map_err(|e| broken(&e))?;
        let size = entry.size();
        let mut output = fs::File::create_new(&target).map_err(|e| e.to_string())?;
        let mut written = 0u64;
        loop {
            // Reading to the end is what makes the reader check the CRC.
            let read = entry.read(&mut buffer).map_err(|e| broken(&e))?;
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > size {
                return Err("The update archive holds more data than it declares".to_owned());
            }
            output.write_all(&buffer[..read]).map_err(|e| e.to_string())?;
        }
        if written != size {
            return Err("The update archive is cut off".to_owned());
        }
        set_permissions(&output, *mode).map_err(|e| e.to_string())?;
        total += written;
    }
    Ok(total)
}

/// Of the archive's permissions only "executable" counts: 0755 or 0644, never anything else.
#[cfg(unix)]
fn set_permissions(file: &fs::File, mode: Option<u32>) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if mode.unwrap_or(0) & 0o111 != 0 { 0o755 } else { 0o644 };
    file.set_permissions(fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_permissions(_: &fs::File, _: Option<u32>) -> std::io::Result<()> {
    Ok(())
}

/// The programs a Linux package cannot run without.
const LINUX_PROGRAMS: [&str; 5] = [
    "wh3mm",
    "wh3mm-app",
    "node",
    "lib/webkit2gtk-4.1/WebKitWebProcess",
    "lib/webkit2gtk-4.1/WebKitNetworkProcess",
];

/// An executable x86-64 ELF file.
fn is_linux_program(path: &Path) -> bool {
    let mut header = [0u8; 20];
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !file.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0) {
            return false;
        }
    }
    // Magic, 64 bit, little endian, machine EM_X86_64.
    file.read_exact(&mut header).is_ok() && header.starts_with(b"\x7fELF\x02\x01") && header[18..] == [62, 0]
}

/// The folder to copy from: the staging folder, or its single top folder. It must hold this system's program.
pub(crate) fn update_source_dir(staging: &Path, windows: bool) -> Result<PathBuf, String> {
    let entries: Vec<_> = fs::read_dir(staging)
        .and_then(Iterator::collect)
        .map_err(|e: std::io::Error| e.to_string())?;
    let source = match entries.as_slice() {
        [only] if only.path().is_dir() => only.path(),
        _ => staging.to_path_buf(),
    };
    if !windows {
        if let Some(name) = LINUX_PROGRAMS.iter().find(|name| !is_linux_program(&source.join(name))) {
            return Err(format!("The update archive does not contain a Linux x64 program {name}"));
        }
        let list = fs::read_to_string(source.join(super::FILE_LIST))
            .map_err(|_| format!("The update archive does not contain {}", super::FILE_LIST))?;
        if let Some(name) = list.lines().find(|name| !source.join(name).is_file()) {
            return Err(format!("The update archive is incomplete: {name} is missing"));
        }
        return Ok(source);
    }
    let mut magic = [0u8; 2];
    let is_program = fs::File::open(source.join("wh3mm.exe"))
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && &magic == b"MZ";
    if !is_program {
        return Err("The update archive does not contain wh3mm.exe".to_owned());
    }
    Ok(source)
}
