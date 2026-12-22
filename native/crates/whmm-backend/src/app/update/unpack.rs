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
    let mut entries: Vec<(PathBuf, bool)> = Vec::new();
    let mut declared = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(|e| broken(&e))?;
        let name = entry.name().map_err(|e| broken(&e))?.into_owned();
        let is_dir = entry.is_dir() || name.ends_with('\\');
        let is_link = entry.is_symlink() || entry.external_attributes() & 0x400 != 0;
        if is_link {
            return Err(format!("The update archive contains a link: {name:?}"));
        }
        let components = entry_components(&name)?;
        declared = declared.saturating_add(entry.size());
        if declared > limits.bytes {
            return Err("The update archive unpacks to too much data".to_owned());
        }
        if names.insert(components.join("/").to_lowercase(), is_dir).is_some() {
            return Err(format!("The update archive names a file twice: {name:?}"));
        }
        entries.push((components.iter().collect(), is_dir));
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
    for (index, (relative, is_dir)) in entries.iter().enumerate() {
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
        total += written;
    }
    Ok(total)
}

/// The folder to copy from: the staging folder, or its single top folder. `wh3mm.exe` must be in it.
pub(crate) fn update_source_dir(staging: &Path) -> Result<PathBuf, String> {
    let entries: Vec<_> = fs::read_dir(staging)
        .and_then(Iterator::collect)
        .map_err(|e: std::io::Error| e.to_string())?;
    let source = match entries.as_slice() {
        [only] if only.path().is_dir() => only.path(),
        _ => staging.to_path_buf(),
    };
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
