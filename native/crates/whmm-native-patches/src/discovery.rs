//! `resolvePackageCandidates` of `planner.ts`: the manifests of the enabled packs, in pack order and (FILE) entry order,
//! read within the aggregate budget, parsed, and the optional ones that fail validation either kept (so version selection
//! stays authoritative) or reported as skipped.
use std::sync::Arc;

use whmm_core::js::lower;
use whmm_core::json::{Json, JsonObject};

use crate::decode::PackedFile;
use crate::failure::{NativePatchIdentity, NativePatchPackageError, PlanError, SkippedNotice};
use crate::index::NativePatchPack;
use crate::jsonparse::parse_json_without_duplicate_keys;
use crate::manifest::{parse_and_validate, MAX_MANIFEST_BYTES};
use crate::plan::PlanContext;
use crate::semver;

/// `MAX_TOTAL_MANIFEST_BYTES`.
pub const MAX_TOTAL_MANIFEST_BYTES: usize = 64 * 1024 * 1024;
const MAX_CANDIDATES: usize = 4096;

/// `Candidate` (planner.ts): one manifest of one pack. `manifest` is the validated manifest, or the raw one when
/// `validation_error` is set.
#[derive(Debug, Clone)]
pub struct Candidate {
    /// Identity of the candidate for the planner's prepared-package cache (assigned when the candidates are combined).
    pub uid: usize,
    pub pack: Arc<NativePatchPack>,
    pub manifest_path: String,
    pub manifest_entry: PackedFile,
    pub manifest: Json,
    pub raw_manifest: Vec<u8>,
    pub validation_error: Option<String>,
    /// Set for a candidate built from flow contributions.
    pub flow: Option<FlowCandidate>,
}

/// The `flow*` fields of a `Candidate`.
#[derive(Debug, Clone)]
pub struct FlowCandidate {
    pub template_fingerprint: String,
    pub template_version: String,
    pub provider_names: Vec<String>,
    pub source_pack_paths: Vec<String>,
    /// `flowResolvedParameterValues`: the parameter values the merged inputs resolved to (own properties win over defaults).
    pub resolved_parameter_values: JsonObject,
    /// `flowPayloadsByPath`: embedded payloads by lower-cased path.
    pub payloads: Arc<Vec<(String, Vec<u8>)>>,
}

/// `canonicalPackName`.
pub fn canonical_pack_name(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches('/').to_string()
}

fn starts_with_ignore_ascii_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len() && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// `isNativePatchManifestPackedFile`.
pub fn is_native_patch_manifest_packed_file(packed_file_name: &str) -> bool {
    let name = canonical_pack_name(packed_file_name);
    starts_with_ignore_ascii_case(&name, "whmm_patches/") && lower(&name).ends_with(".wh3patch.json")
}

/// `isNativePatchContributionPackedFile`.
pub fn is_native_patch_contribution_packed_file(packed_file_name: &str) -> bool {
    let name = canonical_pack_name(packed_file_name);
    starts_with_ignore_ascii_case(&name, "whmm_patch_contributions/v1/") && lower(&name).ends_with(".wh3patchcontrib.json")
}

/// `path.posix.normalize`.
pub fn posix_normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let absolute = path.starts_with('/');
    let trailing = path.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(last) if *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let mut body = parts.join("/");
    if body.is_empty() && !absolute {
        body = ".".into();
    }
    if !body.is_empty() && body != "." && trailing {
        body.push('/');
    } else if body == "." && trailing {
        body = "./".into();
    }
    if absolute {
        format!("/{body}")
    } else {
        body
    }
}

/// `normalizedVirtualPath`.
pub fn normalized_virtual_path(name: &str) -> String {
    lower(&posix_normalize(&canonical_pack_name(name)))
}

/// `typeof value === "string"` on `raw?.package?.<key>`.
fn package_text<'a>(raw: &'a Json, key: &str) -> Option<&'a str> {
    raw.as_obj()?.get("package")?.as_obj()?.get(key)?.as_str()
}

/// `resolvePackageCandidates`. `packs` are the enabled packs in launch order.
pub fn resolve_package_candidates(packs: &[Arc<NativePatchPack>], on_skipped_package: &mut dyn FnMut(SkippedNotice), context: &PlanContext) -> Result<Vec<Candidate>, PlanError> {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut total_manifest_bytes = 0usize;
    for pack in packs {
        let patch_entries: Vec<&PackedFile> = pack.entries.iter().filter(|entry| is_native_patch_manifest_packed_file(&entry.name)).collect();
        let mut normalized_names: Vec<String> = Vec::new();
        for entry in &patch_entries {
            let name_key = normalized_virtual_path(&entry.name);
            if normalized_names.contains(&name_key) {
                return Err(PlanError::Plain(format!("duplicate normalized native patch filename '{}' in {}", entry.name, pack.path)));
            }
            normalized_names.push(name_key);
        }
        for entry in patch_entries {
            let raw_name = entry.name.replace('\\', "/");
            let drive_prefix = {
                let bytes = raw_name.as_bytes();
                bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
            };
            if drive_prefix || raw_name.starts_with('/') || raw_name.split('/').any(|part| part == ".." || part.is_empty()) {
                return Err(PlanError::Plain(format!("invalid native patch virtual path '{}' in {}", entry.name, pack.path)));
            }
            let manifest_path = posix_normalize(&raw_name);
            let remaining = MAX_TOTAL_MANIFEST_BYTES as i64 - total_manifest_bytes as i64;
            if remaining <= 0 {
                return Err(PlanError::Plain(format!("native patch manifests exceed the {MAX_TOTAL_MANIFEST_BYTES}-byte aggregate limit")));
            }
            let raw_manifest = context.read_entry(&pack.path, entry, (MAX_MANIFEST_BYTES as i64).min(remaining) as f64, None).map_err(PlanError::Plain)?;
            total_manifest_bytes += raw_manifest.len();
            if total_manifest_bytes > MAX_TOTAL_MANIFEST_BYTES {
                return Err(PlanError::Plain(format!("native patch manifests exceed the {MAX_TOTAL_MANIFEST_BYTES}-byte aggregate limit")));
            }
            let mut validation_error: Option<String> = None;
            let manifest = match parse_and_validate(&raw_manifest) {
                Ok(manifest) => manifest,
                Err(message) => {
                    // Invalid JSON/duplicate keys or an invalid policy cannot opt out of abort.
                    let raw = parse_json_without_duplicate_keys(&String::from_utf8_lossy(&raw_manifest)).ok();
                    let identity = NativePatchIdentity {
                        package_id: raw.as_ref().and_then(|raw| package_text(raw, "id")).map(str::to_string).unwrap_or_else(|| format!("{}:{manifest_path}", pack.path)),
                        package_name: raw.as_ref().and_then(|raw| package_text(raw, "name")).map(str::to_string),
                        source_pack_path: Some(pack.path.clone()),
                        source_mod_name: pack.display_name.clone(),
                    };
                    let policy = raw.as_ref().and_then(|raw| raw.get("on_failure")).and_then(Json::as_str).filter(|policy| *policy == "warn" || *policy == "silent").map(str::to_string);
                    let (Some(raw), Some(policy)) = (raw, policy) else {
                        return Err(PlanError::Package(NativePatchPackageError { message, package_ids: vec![identity.package_id.clone()], packages: vec![identity] }));
                    };
                    if package_text(&raw, "id").is_some() && package_text(&raw, "version").is_some_and(semver::valid) {
                        // Keep version selection authoritative: a broken higher version is skipped as a package,
                        // rather than falling back to a lower version.
                        validation_error = Some(message);
                        raw
                    } else {
                        on_skipped_package(SkippedNotice { identity, policy, message });
                        continue;
                    }
                }
            };
            candidates.push(Candidate { uid: 0, pack: Arc::clone(pack), manifest_path, manifest_entry: entry.clone(), manifest, raw_manifest, validation_error, flow: None });
            if candidates.len() > MAX_CANDIDATES {
                return Err(PlanError::Plain(format!("too many native patch manifest candidates (maximum {MAX_CANDIDATES})")));
            }
        }
    }
    Ok(candidates)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_names_are_ascii_case_insensitive_under_the_folder_and_suffix() {
        assert!(is_native_patch_manifest_packed_file("whmm_patches/a.wh3patch.json"));
        assert!(is_native_patch_manifest_packed_file("\\WHMM_Patches\\Dir\\A.WH3PATCH.JSON"));
        assert!(is_native_patch_manifest_packed_file("//whmm_patches/a.wh3patch.json"));
        assert!(!is_native_patch_manifest_packed_file("whmm_patches/a.json"));
        assert!(!is_native_patch_manifest_packed_file("x/whmm_patches/a.wh3patch.json"));
        assert!(!is_native_patch_manifest_packed_file("whmm_patches.wh3patch.json"));
        // a long s does not fold to s in a JavaScript /i regular expression
        assert!(!is_native_patch_manifest_packed_file("whmm_patche\u{17f}/a.wh3patch.json"));
        assert!(is_native_patch_contribution_packed_file("whmm_patch_contributions/v1/x.wh3patchcontrib.json"));
        assert!(!is_native_patch_contribution_packed_file("whmm_patch_contributions/v2/x.wh3patchcontrib.json"));
    }

    #[test]
    fn virtual_paths_normalise_like_posix_and_lower_case() {
        assert_eq!(posix_normalize("a/./b//c/../d"), "a/b/d");
        assert_eq!(posix_normalize("a/b/"), "a/b/");
        assert_eq!(posix_normalize(""), ".");
        assert_eq!(posix_normalize("../a"), "../a");
        assert_eq!(posix_normalize("/../a"), "/a");
        assert_eq!(normalized_virtual_path("\\Whmm_Patches\\A\\.\\B.wh3patch.json"), "whmm_patches/a/b.wh3patch.json");
        // JavaScript toLowerCase expands the dotted capital I to two code points
        assert_eq!(normalized_virtual_path("whmm_patches/\u{130}.wh3patch.json"), "whmm_patches/i\u{307}.wh3patch.json");
    }

    fn pack(entries: &[&str]) -> Arc<NativePatchPack> {
        Arc::new(NativePatchPack {
            path: "C:/none/x.pack".into(),
            entries: entries.iter().map(|name| PackedFile { name: (*name).into(), file_size: 1.0, start_pos: 0.0, is_compressed: false }).collect(),
            priority: 0,
            display_name: None,
        })
    }

    fn discover(packs: &[Arc<NativePatchPack>]) -> Result<Vec<Candidate>, PlanError> {
        resolve_package_candidates(packs, &mut |_| {}, &PlanContext::new())
    }

    #[test]
    fn duplicates_and_bad_virtual_paths_are_refused_before_any_read() {
        let duplicate = discover(&[pack(&["whmm_patches/a.wh3patch.json", "WHMM_PATCHES\\A.wh3patch.json"])]).unwrap_err();
        assert_eq!(duplicate.message(), "duplicate normalized native patch filename 'WHMM_PATCHES\\A.wh3patch.json' in C:/none/x.pack");
        for name in ["whmm_patches/../a.wh3patch.json", "whmm_patches//a.wh3patch.json", "whmm_patches/c:/a.wh3patch.json"] {
            let message = discover(&[pack(&[name])]).map(|_| ()).unwrap_err();
            if name.contains("c:") {
                // a drive prefix only counts at the start; the file does not exist, so the read fails instead
                assert!(message.message().contains("C:/none/x.pack"), "{}", message.message());
            } else {
                assert_eq!(message.message(), format!("invalid native patch virtual path '{name}' in C:/none/x.pack"));
            }
        }
        // a leading slash is stripped by the file-name filter but refused by the path check
        let message = discover(&[pack(&["/whmm_patches/a.wh3patch.json"])]).map(|_| ()).unwrap_err();
        assert_eq!(message.message(), "invalid native patch virtual path '/whmm_patches/a.wh3patch.json' in C:/none/x.pack");
    }

    #[test]
    fn a_pack_without_manifests_adds_nothing() {
        assert!(discover(&[pack(&["db/x_tables/y", "whmm_patches/readme.txt"])]).unwrap().is_empty());
    }
}
