//! `resolveFlowContributionCandidates` of `planner.ts`: the saved and terminal flow contributions are parsed, grouped by
//! template identity and merged into one candidate per template, before failure policies or version selection run.
use std::sync::Arc;

use whmm_core::js::cmp_utf16;
use whmm_core::json::{Json, JsonObject};

use crate::compose::{package_id, validate_fixup_and_parameter_fields, validate_reference_symbols};
use crate::contribution::{parse_native_patch_flow_contribution, raw_source_mod_name, ParsedContribution};
use crate::decode::PackedFile;
use crate::discovery::{is_native_patch_contribution_packed_file, normalized_virtual_path, Candidate, FlowCandidate};
use crate::failure::{native_patch_identity, NativePatchIdentity, NativePatchPackageError, PlanError};
use crate::index::{path_identity, NativePatchPack};
use crate::jsx::{get, text};
use crate::plan::PlanContext;
use crate::template::canonical;

const MAX_CONTRIBUTION_BYTES: f64 = 160.0 * 1024.0 * 1024.0;
const MAX_TOTAL_PAYLOAD_BYTES: f64 = 512.0 * 1024.0 * 1024.0;
const MAX_INPUT_ROWS: usize = 100_000;
const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;
const MAX_CONTRIBUTIONS: usize = 4096;

/// `NativePatchFlowRuntimeContribution`: a terminal flow's contribution, kept for the current launch.
#[derive(Debug, Clone)]
pub struct RuntimeContribution {
    pub source_pack_path: String,
    pub source_mod_name: String,
    pub file_name: String,
    pub bytes: Vec<u8>,
}

/// An enabled pack and the original mod paths it stands for (D-NP-SOURCE-PATH): a terminal contribution whose source path
/// is one of them belongs to this pack.
#[derive(Debug, Clone)]
pub struct EnabledPack {
    pub pack: Arc<NativePatchPack>,
    pub source_paths: Vec<String>,
}

struct Source {
    pack: Arc<NativePatchPack>,
    entries: Vec<(PackedFile, Option<Vec<u8>>)>,
}

struct Provider {
    parsed: ParsedContribution,
    candidate: Candidate,
}

fn provider_name(provider: &Provider, containing_pack: &str) -> String {
    format!("{containing_pack} [{} :: {} :: node {}]", provider.parsed.provenance.source_pack, provider.parsed.provenance.flow_file, provider.parsed.provenance.node_id)
}

fn contribution_identity(provider: &Provider) -> NativePatchIdentity {
    NativePatchIdentity {
        package_id: provider.parsed.template.id.clone(),
        package_name: get(&provider.candidate.manifest, "package").and_then(|package| text(package, "name")).map(str::to_string),
        source_pack_path: Some(provider.candidate.pack.path.clone()),
        source_mod_name: Some(provider.parsed.provenance.source_pack.clone()),
    }
}

/// `nativePatchFlowError`.
fn flow_error(message: String, providers: &[&Provider], fallback_packs: &[&NativePatchPack], fallback_source_mod_name: Option<&str>) -> PlanError {
    let mut identities: Vec<NativePatchIdentity> = providers.iter().map(|provider| contribution_identity(provider)).collect();
    for pack in fallback_packs {
        let source_mod_name = fallback_source_mod_name.map(str::to_string).or_else(|| pack.display_name.clone());
        if identities.iter().any(|identity| identity.source_pack_path.as_deref() == Some(pack.path.as_str()) && identity.source_mod_name == source_mod_name) {
            continue;
        }
        identities.push(NativePatchIdentity {
            package_id: "native-patch-flow-contribution".into(),
            package_name: Some("Native Patch flow contribution".into()),
            source_pack_path: Some(pack.path.clone()),
            source_mod_name,
        });
    }
    let mut package_ids: Vec<String> = Vec::new();
    for identity in &identities {
        if !package_ids.contains(&identity.package_id) {
            package_ids.push(identity.package_id.clone());
        }
    }
    PlanError::Package(NativePatchPackageError { message, package_ids, packages: identities })
}

fn provider_refs(providers: &[Provider]) -> Vec<&Provider> {
    providers.iter().collect()
}

fn input_rows<'a>(provider: &'a Provider, id: &str) -> &'a [Json] {
    provider.parsed.inputs.tables.iter().find(|(table_id, _)| table_id == id).map_or(&[], |(_, rows)| rows.as_slice())
}

struct Group {
    values: Vec<String>,
    row_by_value: Vec<(String, Json)>,
    provider: usize,
}

/// `resolveFlowContributionCandidates`.
pub fn resolve_flow_contribution_candidates(
    packs: &[EnabledPack],
    standalone_candidates: &[Candidate],
    runtime_contributions: &[RuntimeContribution],
    context: &PlanContext,
) -> Result<Vec<Candidate>, PlanError> {
    let mut grouped: Vec<(String, Vec<usize>)> = Vec::new();
    let mut identity_by_id: Vec<(String, String, String, usize)> = Vec::new();
    let mut providers: Vec<Provider> = Vec::new();
    let mut aggregate_bytes = 0.0;
    let mut aggregate_input_rows = 0usize;
    let mut aggregate_input_bytes = 0usize;
    let mut contribution_count = 0usize;
    let mut sources: Vec<Source> = packs
        .iter()
        .map(|enabled| Source {
            pack: Arc::clone(&enabled.pack),
            entries: enabled.pack.entries.iter().filter(|entry| is_native_patch_contribution_packed_file(&entry.name)).map(|entry| (entry.clone(), None)).collect(),
        })
        .collect();
    let first_runtime_source = sources.len();
    let mut runtime_keys: Vec<String> = Vec::new();
    for contribution in runtime_contributions {
        // D-NP-SOURCE-PATH: a source path an enabled pack stands for belongs to that pack (its path, priority and name).
        let exact = packs.iter().find(|enabled| enabled.pack.path == contribution.source_pack_path);
        let mapped = if exact.is_some() { None } else { packs.iter().find(|enabled| enabled.source_paths.iter().any(|path| path_identity(path) == path_identity(&contribution.source_pack_path))) };
        let key = mapped.map_or_else(|| contribution.source_pack_path.clone(), |enabled| enabled.pack.path.clone());
        let slot = match runtime_keys.iter().position(|existing| *existing == key) {
            Some(slot) => first_runtime_source + slot,
            None => {
                let pack = NativePatchPack {
                    path: key.clone(),
                    entries: Vec::new(),
                    priority: exact.or(mapped).map_or(packs.len() as i64, |enabled| enabled.pack.priority),
                    display_name: Some(mapped.and_then(|enabled| enabled.pack.display_name.clone()).unwrap_or_else(|| contribution.source_mod_name.clone())),
                };
                runtime_keys.push(key);
                sources.push(Source { pack: Arc::new(pack), entries: Vec::new() });
                sources.len() - 1
            }
        };
        let entry = PackedFile { name: contribution.file_name.clone(), start_pos: 0.0, file_size: contribution.bytes.len() as f64, is_compressed: false };
        sources[slot].entries.push((entry, Some(contribution.bytes.clone())));
    }

    for source in &sources {
        let pack = &source.pack;
        let mut normalized_names: Vec<String> = Vec::new();
        for (entry, bytes) in &source.entries {
            let key = normalized_virtual_path(&entry.name);
            if normalized_names.contains(&key) {
                return Err(flow_error(format!("duplicate normalized native patch contribution filename '{}' in {}", entry.name, pack.path), &provider_refs(&providers), &[pack], None));
            }
            normalized_names.push(key);
            if entry.file_size > MAX_CONTRIBUTION_BYTES + 1024.0 * 1024.0 {
                return Err(flow_error(format!("native patch contribution {} in {} exceeds the stored-size limit", entry.name, pack.path), &provider_refs(&providers), &[pack], None));
            }
            if aggregate_bytes + entry.file_size > MAX_TOTAL_PAYLOAD_BYTES {
                return Err(flow_error("native patch flow contributions exceed the aggregate 512 MiB input limit".into(), &provider_refs(&providers), &[pack], None));
            }
            let mut raw_contribution: Option<Vec<u8>> = None;
            let attempt = (|| -> Result<ParsedContribution, String> {
                let raw = match bytes {
                    Some(bytes) => bytes.clone(),
                    None => context.read_entry(&pack.path, entry, MAX_CONTRIBUTION_BYTES, None)?,
                };
                aggregate_bytes += raw.len() as f64;
                raw_contribution = Some(raw);
                if aggregate_bytes > MAX_TOTAL_PAYLOAD_BYTES {
                    return Err("native patch flow contributions exceed the aggregate 512 MiB input limit".into());
                }
                parse_native_patch_flow_contribution(raw_contribution.as_deref().unwrap_or(&[]))
            })();
            let parsed = match attempt {
                Ok(parsed) => parsed,
                Err(message) => {
                    let source_mod_name = raw_contribution.as_deref().and_then(raw_source_mod_name);
                    return Err(flow_error(
                        format!("native patch flow contribution {} in {} is invalid: {message}", entry.name, pack.path),
                        &provider_refs(&providers),
                        &[pack],
                        source_mod_name.as_deref(),
                    ));
                }
            };
            let template = &parsed.template;
            let provider = Provider {
                candidate: Candidate {
                    uid: 0,
                    pack: Arc::clone(pack),
                    manifest_path: format!("whmm_patch_templates/{}.embedded.json", template.id),
                    manifest_entry: entry.clone(),
                    manifest: template.native_patch.clone(),
                    raw_manifest: template.raw.clone(),
                    validation_error: None,
                    flow: Some(FlowCandidate {
                        template_fingerprint: template.fingerprint.clone(),
                        template_version: template.version.clone(),
                        provider_names: Vec::new(),
                        source_pack_paths: vec![pack.path.clone()],
                        resolved_parameter_values: JsonObject::new(),
                        payloads: Arc::new(parsed.payload_by_path.clone()),
                    }),
                },
                parsed,
            };
            let name = provider_name(&provider, &pack.path);
            let identity = (provider.parsed.template.id.clone(), provider.parsed.template.version.clone(), provider.parsed.template.fingerprint.clone());
            if let Some((_, previous_version, previous_fingerprint, previous)) = identity_by_id.iter().find(|(id, _, _, _)| *id == identity.0) {
                if *previous_version != identity.1 || *previous_fingerprint != identity.2 {
                    let previous_provider = &providers[*previous];
                    let message = format!(
                        "incompatible native patch templates for {}: {} ({previous_version}) and {name} ({})",
                        identity.0,
                        provider_name(previous_provider, &previous_provider.candidate.pack.path),
                        identity.1
                    );
                    return Err(flow_error(message, &[previous_provider, &provider], &[], None));
                }
            }
            contribution_count += 1;
            if contribution_count > MAX_CONTRIBUTIONS {
                let mut all = provider_refs(&providers);
                all.push(&provider);
                return Err(flow_error("too many native patch flow contributions (maximum 4096)".into(), &all, &[], None));
            }
            let index = providers.len();
            match identity_by_id.iter_mut().find(|(id, _, _, _)| *id == identity.0) {
                Some(slot) => *slot = (identity.0.clone(), identity.1.clone(), identity.2.clone(), index),
                None => identity_by_id.push((identity.0.clone(), identity.1.clone(), identity.2.clone(), index)),
            }
            aggregate_input_rows += provider.parsed.input_rows();
            aggregate_input_bytes += provider.parsed.inputs_json_bytes();
            let group_key = format!("{}\0{}\0{}", identity.0, identity.1, identity.2);
            providers.push(provider);
            if aggregate_input_rows > MAX_INPUT_ROWS {
                return Err(flow_error("aggregate native patch flow inputs exceed the 100000-row limit".into(), &provider_refs(&providers), &[], None));
            }
            if aggregate_input_bytes > MAX_INPUT_BYTES {
                return Err(flow_error("aggregate native patch flow inputs exceed the 64 MiB limit".into(), &provider_refs(&providers), &[], None));
            }
            match grouped.iter_mut().find(|(key, _)| *key == group_key) {
                Some((_, members)) => members.push(index),
                None => grouped.push((group_key, vec![index])),
            }
        }
    }

    let mut result: Vec<Candidate> = Vec::new();
    for (_, members) in &grouped {
        let group: Vec<&Provider> = members.iter().map(|index| &providers[*index]).collect();
        let first = group[0];
        let manifest = &first.candidate.manifest;
        let id = package_id(manifest).to_string();
        if let Some(collision) = standalone_candidates.iter().find(|candidate| package_id(&candidate.manifest) == id) {
            let mut identities: Vec<NativePatchIdentity> = group.iter().map(|provider| contribution_identity(provider)).collect();
            identities.push(native_patch_identity(collision));
            let mut package_ids: Vec<String> = Vec::new();
            for identity in &identities {
                if !package_ids.contains(&identity.package_id) {
                    package_ids.push(identity.package_id.clone());
                }
            }
            return Err(PlanError::Package(NativePatchPackageError {
                message: format!("native patch contribution package '{id}' collides with standalone package {} in {}", collision.manifest_path, collision.pack.path),
                package_ids,
                packages: identities,
            }));
        }
        let mut parameter_values = JsonObject::new();
        let template = &first.parsed.template;
        let has_parameter = |parameter: &str| crate::jsx::array(manifest, "parameters").iter().any(|candidate| text(candidate, "id") == Some(parameter));
        for (input_id, parameter) in &template.scalars {
            let mut first_value: Json = Json::Null;
            let mut first_provider: Option<&Provider> = None;
            for provider in &group {
                let value = provider.parsed.inputs.scalars.get(input_id).cloned().unwrap_or(Json::Null);
                match first_provider {
                    None => {
                        first_value = value;
                        first_provider = Some(provider);
                    }
                    Some(first_seen) if canonical(&value) != canonical(&first_value) => {
                        return Err(flow_error(
                            format!(
                                "conflicting scalar input '{input_id}' for package '{id}': {} and {}",
                                provider_name(first_seen, &first_seen.candidate.pack.path),
                                provider_name(provider, &provider.candidate.pack.path)
                            ),
                            &[first_seen, provider],
                            &[],
                            None,
                        ));
                    }
                    Some(_) => {}
                }
            }
            if !has_parameter(parameter) {
                return Err(flow_error(format!("template scalar parameter '{parameter}' disappeared during validation"), &group, &[], None));
            }
            parameter_values.insert(parameter.clone(), first_value);
        }

        let mut total_merged_rows = 0usize;
        for input in &template.tables {
            let mut rows_by_group: Vec<(String, Group)> = Vec::new();
            for (provider_index, provider) in group.iter().enumerate() {
                let mut groups: Vec<(String, Vec<(String, Json)>)> = Vec::new();
                for row in input_rows(provider, &input.id) {
                    let group_key = js_key(row, &input.group_by);
                    let value = js_key(row, &input.value_column);
                    let slot = match groups.iter().position(|(key, _)| *key == group_key) {
                        Some(slot) => slot,
                        None => {
                            groups.push((group_key, Vec::new()));
                            groups.len() - 1
                        }
                    };
                    match groups[slot].1.iter_mut().find(|(existing, _)| *existing == value) {
                        Some(entry) => entry.1 = row.clone(),
                        None => groups[slot].1.push((value, row.clone())),
                    }
                }
                for (group_key, row_by_value) in groups {
                    let mut values: Vec<String> = row_by_value.iter().map(|(value, _)| value.clone()).collect();
                    values.sort_by(|a, b| cmp_utf16(a, b));
                    match rows_by_group.iter().find(|(key, _)| *key == group_key) {
                        Some((_, existing)) => {
                            if existing.values != values {
                                let existing_provider = group[existing.provider];
                                return Err(flow_error(
                                    format!(
                                        "conflicting table group '{group_key}' for package '{id}' input '{}': {} and {}",
                                        input.id,
                                        provider_name(existing_provider, &existing_provider.candidate.pack.path),
                                        provider_name(provider, &provider.candidate.pack.path)
                                    ),
                                    &[existing_provider, provider],
                                    &[],
                                    None,
                                ));
                            }
                        }
                        None => rows_by_group.push((group_key, Group { values, row_by_value, provider: provider_index })),
                    }
                }
            }
            rows_by_group.sort_by(|(first_key, _), (second_key, _)| cmp_utf16(first_key, second_key));
            let merged_rows: Vec<Json> = rows_by_group
                .iter()
                .flat_map(|(_, group)| group.values.iter().map(|value| group.row_by_value.iter().find(|(existing, _)| existing == value).map(|(_, row)| row.clone()).unwrap_or(Json::Null)))
                .collect();
            total_merged_rows += merged_rows.len();
            if total_merged_rows > MAX_INPUT_ROWS {
                return Err(flow_error(format!("merged table inputs for package '{id}' exceed the aggregate row limit"), &group, &[], None));
            }
            if merged_rows.len() as f64 > input.max_rows {
                return Err(flow_error(
                    format!("merged table input '{}' for package '{id}' exceeds max_rows {}", input.id, whmm_core::js::number_to_string(input.max_rows)),
                    &group,
                    &[],
                    None,
                ));
            }
            parameter_values.insert(input.parameter.clone(), Json::Arr(merged_rows));
        }
        if !template.tables.is_empty() && total_merged_rows == 0 {
            continue;
        }

        let mut candidate = first.candidate.clone();
        let mut source_pack_paths: Vec<String> = Vec::new();
        for provider in &group {
            if !source_pack_paths.contains(&provider.candidate.pack.path) {
                source_pack_paths.push(provider.candidate.pack.path.clone());
            }
        }
        let mut source_mod_names: Vec<&str> = Vec::new();
        for provider in &group {
            if !source_mod_names.contains(&provider.parsed.provenance.source_pack.as_str()) {
                source_mod_names.push(&provider.parsed.provenance.source_pack);
            }
        }
        if let Some(flow) = candidate.flow.as_mut() {
            flow.provider_names = group.iter().map(|provider| provider_name(provider, &provider.candidate.pack.path)).collect();
            flow.source_pack_paths = source_pack_paths;
            flow.resolved_parameter_values = parameter_values;
        }
        candidate.pack = Arc::new(NativePatchPack {
            priority: group.iter().map(|provider| provider.candidate.pack.priority).max().unwrap_or(0),
            display_name: Some(source_mod_names.join(", ")),
            ..(*first.candidate.pack).clone()
        });
        // Contributions are author-authored generated inputs. Validate their destinations before package failure policies
        // are considered so warn/silent can never discard malformed data.
        if let Err(message) = validate_reference_symbols(&candidate.manifest).and_then(|()| validate_fixup_and_parameter_fields(&candidate.manifest)) {
            return Err(flow_error(message, &group, &[], None));
        }
        result.push(candidate);
    }
    Ok(result)
}

/// `String(row[column])`.
fn js_key(row: &Json, column: &str) -> String {
    row.get(column).map_or_else(|| "undefined".to_string(), Json::to_js_string)
}
