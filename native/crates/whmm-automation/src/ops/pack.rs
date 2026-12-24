//! `pack_info`, `pack_list_files` and `pack_read_file`.
use whmm_core::js::cmp_utf16;
use whmm_core::json::JsonObject;
use whmm_core::search_text::{is_text_path, normalize_name};

use super::{count, flag, optional_text, page, publish, report, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Code, Result};
use crate::glob::Glob;
use crate::object;
use crate::pack_access::{open_pack, Pack};
use crate::policy::normalize_internal_pack_path;
use crate::value::Value;

fn done(mut data: Value, report_path: Option<String>) -> Result<Outcome> {
    if let Some(path) = report_path {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: Vec::new(),
    })
}

/// `packMetadata`.
pub(super) fn metadata(index: &whmm_core::pack::PackIndex) -> Value {
    let header = &index.header;
    object!(
        "path" => &index.path,
        "game" => index.game.id(),
        "header" => header.signature.iter().map(|b| (b & 0x7f) as char).collect::<String>(),
        "byteMask" => header.byte_mask,
        "isMovie" => (header.byte_mask & 0x7) == 4,
        "refFileCount" => header.ref_file_count,
        "dependencyIndexSize" => header.dependency_index_size,
        "dependencies" => Value::strings(&index.dependencies),
        "fileCount" => index.entries.len(),
        "fileIndexSize" => header.file_index_size,
        "dataStart" => index.data_start,
        "fileSize" => index.file_size,
        "trailingBytes" => index.trailing_bytes.len(),
    )
}

pub(super) fn info(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let index = pack.index();
    let data = metadata(index);
    let report_path = report(context, request, std::slice::from_ref(&index.path), &data)?;
    done(data, report_path)
}

/// `isPackedPathMatch`: the prefix and glob filter on entry names, without case.
pub(super) struct PathFilter {
    prefix: Option<String>,
    glob: Option<Glob>,
}

impl PathFilter {
    pub(super) fn new(prefix: Option<&str>, pattern: Option<&str>) -> Result<Self> {
        let prefix = match prefix.filter(|p| !p.is_empty()) {
            Some(prefix) => Some(
                normalize_internal_pack_path(prefix)?
                    .replace('\\', "/")
                    .to_lowercase(),
            ),
            None => None,
        };
        let glob = match pattern.filter(|p| !p.is_empty()) {
            Some(pattern) => Some(Glob::new(&pattern.replace('\\', "/").to_lowercase())?),
            None => None,
        };
        Ok(Self { prefix, glob })
    }

    pub(super) fn matches(&self, name: &str) -> bool {
        if self.prefix.is_none() && self.glob.is_none() {
            return true;
        }
        let normalized = name.replace('\\', "/").to_lowercase();
        self.prefix
            .as_ref()
            .is_none_or(|prefix| normalized.starts_with(prefix))
            && self
                .glob
                .as_ref()
                .is_none_or(|glob| glob.matches(&normalized))
    }
}

pub(super) fn list_files(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let entries = &pack.index().entries;
    // The filter is only built, and so only rejected, when there is an entry to test.
    let filter = match entries.is_empty() {
        true => PathFilter::new(None, None)?,
        false => PathFilter::new(
            optional_text(request, "pathPrefix"),
            optional_text(request, "glob"),
        )?,
    };
    let mut files: Vec<(String, usize)> = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| filter.matches(&entry.name))
        .map(|(index, entry)| (entry.name.to_lowercase(), index))
        .collect();
    files.sort_by(|a, b| {
        cmp_utf16(&a.0, &b.0).then_with(|| cmp_utf16(&entries[a.1].name, &entries[b.1].name))
    });
    let files: Vec<Value> = files
        .into_iter()
        .map(|(_, index)| {
            let entry = &entries[index];
            let mut file =
                object!("path" => &entry.name, "size" => entry.file_size, "compressed" => entry.is_compressed);
            if let Some(hash) = entry.file_name_hash {
                file.set("fileNameHash", hash);
            }
            file
        })
        .collect();

    let wants_report = optional_text(request, "reportPath").is_some();
    let all = wants_report.then(|| files.clone());
    let mut result = object!("packPath" => pack.path());
    page(
        &mut result,
        files,
        count(request, "offset"),
        count(request, "limit"),
    );
    let report_path = match all {
        Some(all) => {
            let full = object!(
                "packPath" => pack.path(),
                "total" => all.len(),
                "items" => all,
                "preview" => result.clone(),
            );
            report(context, request, &[pack.path().to_string()], &full)?
        }
        None => None,
    };
    done(result, report_path)
}

/// The exact path first, else a glob such as `**/name.lua` that must match exactly one file.
fn find_entry_or_glob(pack: &Pack, file_path: &str) -> Result<usize> {
    match pack.find_entry(file_path) {
        Err(error)
            if error.code == Code::Validation && file_path.contains(['*', '?', '[', '{']) => {}
        other => return other,
    }
    let filter = PathFilter::new(None, Some(file_path))?;
    let entries = &pack.index().entries;
    let matches: Vec<usize> = (0..entries.len())
        .filter(|i| filter.matches(&entries[*i].name))
        .collect();
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(AutomationError::new(
            Code::Validation,
            format!("No packed file matches {file_path}"),
        )),
        found => Err(AutomationError::with(
            Code::Conflict,
            format!("{file_path} matches {found} files; narrow the pattern (see pack list --glob)"),
            object!(
                "matches" => Value::strings(matches.iter().take(20).map(|i| &entries[*i].name)),
                "truncated" => found > 20,
            ),
        )),
    }
}

pub(super) fn read_file(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let pack = open_pack(context, text(request, "packPath"))?;
    let index = find_entry_or_glob(&pack, text(request, "filePath"))?;
    let entry = pack.entry(index);
    let changed = "Pack changed since its index was read";
    pack.check_unchanged(changed)?;
    let buffer = pack.read_payload(context, index)?;
    pack.check_unchanged(changed)?;
    let is_text = is_text_path(&normalize_name(&entry.name));
    let extract_to = optional_text(request, "extractTo");
    let mut data = object!(
        "packPath" => pack.path(),
        "filePath" => &entry.name,
        "size" => buffer.len(),
        "compressed" => entry.is_compressed,
        "sha256" => whmm_core::sha256::sha256_hex(&buffer),
    );
    if is_text {
        let content = whmm_search::units::decode_packed_text(&buffer);
        let (offset, limit) = (count(request, "offset"), count(request, "limit"));
        let end = offset.saturating_add(limit);
        data.set(
            "content",
            Value::utf16(&content[offset.min(content.len())..end.min(content.len())]),
        );
        data.set("offset", offset);
        data.set(
            "returnedChars",
            limit.min(content.len().saturating_sub(offset)),
        );
        data.set("truncated", end < content.len());
    } else {
        data.set("binary", true);
        if extract_to.is_none() {
            data.set("extractionRequired", true);
        }
    }
    let sources = [pack.path().to_string()];
    if let Some(output) = extract_to {
        let published = publish(
            context,
            output,
            flag(request, "overwrite"),
            &sources,
            &buffer,
        )?;
        data.set("extractedTo", published);
    }
    let report_path = report(context, request, &sources, &data)?;
    done(data, report_path)
}
