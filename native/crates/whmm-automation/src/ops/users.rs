//! `asset_users` of `assetUsers.ts`: the units whose visuals reach a changed path.
use std::collections::{HashMap, HashSet};

use whmm_core::collation;
use whmm_core::js::cmp_utf16;
use whmm_core::json::{Json, JsonObject};

use super::localization::environment_inputs;
use super::{count, optional_text, report, strings, text, Outcome};
use crate::context::Context;
use crate::error::{AutomationError, Result};
use crate::glob::Glob;
use crate::object;
use crate::policy::{self, normalize_internal_pack_path, pack_file_path_key};
use crate::references::incoming::{self, Limits};
use crate::references::rows::{diagnostic, js_text, Session};
use crate::references::store::Store;
use crate::references::units::visual_index;
use crate::references::visual_roots::{self, UnitRoot};
use crate::references::{prepare, resolve_asset, ProviderKind, Status};
use crate::value::Value;

/// Diagnostics without repeats: all of them, and those about usage and about metadata.
#[derive(Default)]
struct Notes {
    all: (Vec<Value>, HashSet<String>),
    usage: (Vec<Value>, HashSet<String>),
    metadata: (Vec<Value>, HashSet<String>),
}

fn add(
    all: &mut (Vec<Value>, HashSet<String>),
    into: &mut (Vec<Value>, HashSet<String>),
    items: &[Value],
) {
    for item in items {
        let part = |key: &str| item.get(key).map_or_else(String::new, js_text);
        let signature = format!("{}\0{}\0{}", part("code"), part("path"), part("message"));
        if into.1.insert(signature.clone()) {
            into.0.push(item.clone());
        }
        if all.1.insert(signature) {
            all.0.push(item.clone());
        }
    }
}

impl Notes {
    fn usage(&mut self, items: &[Value]) {
        add(&mut self.all, &mut self.usage, items);
    }
    fn metadata(&mut self, items: &[Value]) {
        add(&mut self.all, &mut self.metadata, items);
    }
}

/// A confirmed or candidate path from a unit visual root to a changed path.
struct UserRoot {
    path: String,
    path_key: String,
    root_kind: &'static str,
    reason: String,
    evidence: Value,
    chain: Vec<Value>,
}

impl UserRoot {
    fn value(&self) -> Value {
        object!(
            "path" => &self.path,
            "rootKind" => self.root_kind,
            "reason" => &self.reason,
            "evidence" => self.evidence.clone(),
            "chain" => self.chain.clone(),
        )
    }
}

struct User {
    unit_key: String,
    land_unit_key: String,
    localized_name: Value,
    loc_key: String,
    roster: Value,
    campaign_rules: Value,
    art_candidates: Value,
    roots: Vec<UserRoot>,
    signatures: HashSet<String>,
}

impl User {
    fn new(root: &UnitRoot) -> Self {
        Self {
            unit_key: root.unit_key.clone(),
            land_unit_key: root.land_unit_key.clone(),
            localized_name: root.localized_name.clone(),
            loc_key: root.loc_key.clone(),
            roster: roster(
                root.scope_source,
                root.unscoped,
                &root.factions,
                &root.custom_battle_permissions,
            ),
            campaign_rules: root.campaign_rules.clone(),
            art_candidates: root.character_art_candidates.clone(),
            roots: Vec::new(),
            signatures: HashSet::new(),
        }
    }

    /// `String(user.unitKey)`, where a missing key is `null`.
    fn key_text(&self) -> &str {
        match self.unit_key.is_empty() {
            true => "null",
            false => &self.unit_key,
        }
    }

    fn value(&self) -> Value {
        let unit = match self.unit_key.is_empty() {
            true => Value::Null,
            false => Value::from(&self.unit_key),
        };
        object!(
            "unitKey" => unit.clone(),
            "mainUnitKey" => unit,
            "landUnitKey" => &self.land_unit_key,
            "localizedName" => self.localized_name.clone(),
            "locKey" => &self.loc_key,
            "roster" => self.roster.clone(),
            "campaignRules" => self.campaign_rules.clone(),
            "conditionalCharacterArtCandidates" => self.art_candidates.clone(),
            "roots" => self.roots.iter().map(UserRoot::value).collect::<Vec<_>>(),
        )
    }
}

fn roster(scope_source: &str, unscoped: bool, factions: &Value, permissions: &Value) -> Value {
    object!(
        "scopeSource" => scope_source,
        "unscoped" => unscoped,
        "factions" => factions.clone(),
        "customBattlePermissions" => permissions.clone(),
    )
}

/// The users of one path, in the order they were found.
#[derive(Default)]
struct Users {
    list: Vec<Option<User>>,
    by_identity: HashMap<String, usize>,
}

fn path_key(value: &str) -> Result<String> {
    Ok(pack_file_path_key(&normalize_internal_pack_path(value)?))
}

fn same_physical(left: &str, right: &str) -> bool {
    let (left, right) = (policy::resolve(left), policy::resolve(right));
    match cfg!(windows) {
        true => left.to_lowercase() == right.to_lowercase(),
        false => left == right,
    }
}

fn normalize_root_glob(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if value.is_empty() || value.contains('\0') || value.starts_with(['/', '\\']) || drive {
        return Err(AutomationError::invalid(format!(
            "Invalid visual root glob: {}",
            Value::from(value).to_json()
        )));
    }
    let normalized = value.replace('\\', "/");
    if normalized.split('/').any(|segment| segment == "..") {
        return Err(AutomationError::invalid(format!(
            "Visual root glob cannot contain parent segments: {value}"
        )));
    }
    Ok(normalized.to_lowercase())
}

/// Root positions by path key, both in the order they were found.
fn group_by_path(
    roots: &[UnitRoot],
    keys: &[String],
    keep: impl Fn(&str) -> bool,
) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    let mut by_key: HashMap<&str, usize> = HashMap::new();
    for (position, key) in keys.iter().enumerate().take(roots.len()) {
        let key = key.as_str();
        if !keep(key) {
            continue;
        }
        let group = *by_key.entry(key).or_insert_with(|| {
            groups.push((key.to_string(), Vec::new()));
            groups.len() - 1
        });
        groups[group].1.push(position);
    }
    groups
}

struct Target<'u> {
    /// Everything before `total`.
    head: Value,
    /// Built into values only when shown: all of them can be many times the size of a page.
    users: Vec<&'u User>,
}

impl Target<'_> {
    fn value(&self, offset: usize, limit: usize, paged: bool) -> Value {
        let total = self.users.len();
        let end = offset.saturating_add(limit);
        let shown = match paged {
            true => &self.users[offset.min(total)..end.min(total)],
            false => &self.users[..],
        };
        let users: Vec<Value> = shown.iter().map(|user| user.value()).collect();
        let mut value = self.head.clone();
        value.set("total", total);
        value.set("offset", offset);
        value.set("limit", limit);
        value.set(
            "nextOffset",
            match end < total {
                true => Value::from(end),
                false => Value::Null,
            },
        );
        value.set("hasMore", end < total);
        value.set("users", users);
        value
    }
}

pub(super) fn users(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let single = optional_text(request, "targetPath");
    let many = match request.get("targetPaths") {
        Some(Json::Arr(_)) => Some(strings(request, "targetPaths")),
        _ => None,
    };
    if single.is_some_and(|path| !path.is_empty()) == many.is_some() {
        return Err(AutomationError::invalid(
            "asset users requires exactly one of targetPath or targetPaths",
        ));
    }
    let given_many = many.is_some();
    let target_paths: Vec<String> = many
        .unwrap_or_else(|| vec![single.unwrap_or_default()])
        .into_iter()
        .map(normalize_internal_pack_path)
        .collect::<Result<_>>()?;
    let pack = text(request, "packPath");
    let target_pack = policy::resolve(pack);
    let unit_keys: Option<Vec<String>> = match request.get("unitKeys") {
        Some(Json::Arr(_)) => {
            let mut keys: Vec<String> = strings(request, "unitKeys")
                .iter()
                .map(|key| key.to_lowercase())
                .collect();
            keys.sort_by(|a, b| cmp_utf16(a, b));
            keys.dedup();
            Some(keys)
        }
        _ => None,
    };
    let unit_filter: Option<HashSet<String>> = unit_keys
        .as_ref()
        .map(|keys| keys.iter().cloned().collect());
    let raw_glob = optional_text(request, "rootGlob");
    let root_glob = raw_glob.map(normalize_root_glob).transpose()?;

    let mut inputs = environment_inputs(request);
    inputs.mod_packs.retain(|path| !same_physical(path, pack));
    inputs.mod_packs.push(pack);
    inputs.visuals_only = true;
    let store = Store::new(context, prepare(context, &inputs)?);
    let mut session = Session::new(&store);
    let mut notes = Notes::default();

    let scan = visual_roots::collect(&mut session, unit_filter.as_ref())?;
    notes.usage(&session.diagnostics);
    let roots = scan.roots;
    let keys: Vec<String> = roots
        .iter()
        .map(|root| path_key(&root.path))
        .collect::<Result<_>>()?;
    let discovered = group_by_path(&roots, &keys, |_| true).len();
    let glob = match &root_glob {
        Some(pattern) => Some(Glob::new(pattern).map_err(|_| {
            AutomationError::invalid(format!(
                "Invalid visual root glob: {}",
                raw_glob.unwrap_or_default()
            ))
        })?),
        None => None,
    };
    let filtered = group_by_path(&roots, &keys, |key| {
        glob.as_ref()
            .is_none_or(|glob| glob.matches(&key.replace('\\', "/").to_lowercase()))
    });
    let filtered_count = filtered.len();
    let target_keys: Vec<String> = target_paths
        .iter()
        .map(|path| path_key(path))
        .collect::<Result<_>>()?;
    let changed: HashSet<&str> = target_keys.iter().map(String::as_str).collect();
    let mut ranked = Vec::new();
    for (key, group) in filtered {
        session.check()?;
        let provider = resolve_asset(&store.env, &roots[group[0]].path, false)?.winner();
        let rank = match provider {
            _ if changed.contains(key.as_str()) => 0,
            Some(winner) if same_physical(store.pack_path(winner), &target_pack) => 1,
            Some(winner) if store.provider(winner).kind == ProviderKind::Mod => 2,
            Some(_) => 3,
            None => 4,
        };
        ranked.push((rank, group));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    let max_roots = count(request, "maxRoots");
    let root_limit = ranked.len() > max_roots;
    ranked.truncate(max_roots);
    let selected_count = ranked.len();
    let selected: Vec<UnitRoot> = ranked
        .into_iter()
        .flat_map(|(_, group)| group)
        .map(|position| roots[position].clone())
        .collect();
    drop(roots);
    if root_limit {
        notes.usage(&[diagnostic(
            "ASSET_USER_ROOT_LIMIT",
            format!("Unit visual root scan reached maxRoots ({max_roots})"),
            None,
        )]);
    }
    let index_targets: &[String] = match selected.is_empty() {
        true => &[],
        false => &target_paths,
    };
    let index = incoming::create(
        &session,
        index_targets,
        count(request, "maxScanSources"),
        count(request, "maxIndexEdges"),
    )?;
    notes.usage(&index.diagnostics);
    let traversal = index.find_many(
        &session,
        &target_paths,
        &selected,
        &Limits {
            max_depth: count(request, "maxDepth"),
            max_nodes: count(request, "maxNodes"),
            max_edges: count(request, "maxEdges"),
            max_work_nodes: Some(count(request, "maxWorkNodes")),
            max_work_edges: Some(count(request, "maxWorkEdges")),
        },
    )?;
    let mut usage_complete = session.complete
        && !root_limit
        && index.complete
        && traversal
            .coverage
            .values()
            .all(|coverage| coverage.complete);
    let mut metadata_complete = true;
    let mut metadata_requested = false;
    let mut missing_tables: Vec<&'static str> = Vec::new();

    let mut users_by_target: HashMap<&str, Users> = HashMap::new();
    let mut target_order: Vec<&str> = Vec::new();
    for key in &target_keys {
        if !users_by_target.contains_key(key.as_str()) {
            target_order.push(key);
        }
        let users = users_by_target.entry(key).or_default();
        for found in traversal.matches.get(key).map_or(&[][..], Vec::as_slice) {
            session.check()?;
            let root = &selected[found.root];
            let identity = format!("{}\0{}", root.unit_key, root.land_unit_key);
            let position = *users.by_identity.entry(identity).or_insert_with(|| {
                users.list.push(Some(User::new(root)));
                users.list.len() - 1
            });
            let Some(user) = &mut users.list[position] else {
                continue;
            };
            let item = UserRoot {
                path: root.path.clone(),
                path_key: path_key(&root.path)?,
                root_kind: root.root_kind,
                reason: root.reason.clone(),
                evidence: root.evidence.clone(),
                chain: found.chain.clone(),
            };
            if user.signatures.insert(item.value().to_json()) {
                user.roots.push(item);
            }
        }
    }

    let matched: HashSet<String> = users_by_target
        .values()
        .flat_map(|users| users.list.iter().flatten())
        .map(|user| user.key_text().to_string())
        .collect();
    if !matched.is_empty() {
        metadata_requested = true;
        // The metadata pass shares what was read, with its own completeness and diagnostics.
        let usage_diagnostics = std::mem::take(&mut session.diagnostics);
        let usage_state = std::mem::replace(&mut session.complete, true);
        let detailed = visual_index(&mut session, Some(&matched), None)?;
        let found_diagnostics = std::mem::replace(&mut session.diagnostics, usage_diagnostics);
        let found_complete = std::mem::replace(&mut session.complete, usage_state);
        missing_tables = detailed.missing_tables.clone();
        missing_tables.sort_unstable();
        missing_tables.dedup();
        metadata_complete = found_complete && missing_tables.is_empty();
        notes.metadata(&found_diagnostics);

        let root_key = |unit: &str, land: &str, path_key: &str, kind: &str, reason: &str| {
            [unit, land, path_key, kind, reason].join("\0")
        };
        let mut detailed_roots: HashMap<String, &UnitRoot> = HashMap::new();
        for root in &detailed.roots {
            let key = root_key(
                &root.unit_key,
                &root.land_unit_key,
                &path_key(&root.path)?,
                root.root_kind,
                &root.reason,
            );
            detailed_roots.insert(key, root);
        }
        let mut details = HashMap::new();
        for unit in &detailed.units {
            details
                .entry((unit.unit_key.as_str(), unit.land_unit_key.as_str()))
                .or_insert(unit);
        }
        for key in &target_order {
            let Some(users) = users_by_target.get_mut(key) else {
                continue;
            };
            for slot in &mut users.list {
                session.check()?;
                let Some(user) = slot else { continue };
                // A user without a main unit key is `null`, which no evidence row equals.
                let detail = match user.unit_key.is_empty() {
                    true => None,
                    false => details.get(&(user.unit_key.as_str(), user.land_unit_key.as_str())),
                };
                let Some(detail) = detail else {
                    metadata_complete = false;
                    let message =
                        format!("Source evidence could not confirm unit {}", user.key_text());
                    notes.metadata(&[diagnostic("UNIT_VISUAL_EVIDENCE_MISSING", message, None)]);
                    *slot = None;
                    continue;
                };
                user.localized_name = detail.localized_name.clone();
                user.loc_key = detail.loc_key.clone();
                user.roster = roster(
                    detail.scope_source,
                    detail.unscoped,
                    &detail.factions,
                    &detail.custom_battle_permissions,
                );
                user.campaign_rules = detail.campaign_rules.clone();
                user.art_candidates = detail.character_art_candidates.clone();
                let roots = std::mem::take(&mut user.roots);
                for mut root in roots {
                    let wanted = root_key(
                        user.key_text(),
                        &user.land_unit_key,
                        &root.path_key,
                        root.root_kind,
                        &root.reason,
                    );
                    match detailed_roots.get(&wanted) {
                        Some(exact) => {
                            root.evidence = exact.evidence.clone();
                            user.roots.push(root);
                        }
                        None => {
                            metadata_complete = false;
                            let message = format!(
                                "Source evidence could not confirm {} for unit {}",
                                root.path,
                                user.key_text()
                            );
                            notes.metadata(&[diagnostic(
                                "UNIT_VISUAL_EVIDENCE_MISSING",
                                message,
                                None,
                            )]);
                        }
                    }
                }
                if user.roots.is_empty() {
                    *slot = None;
                }
            }
        }
    }
    notes.usage(&session.diagnostics);
    usage_complete = usage_complete && session.complete;
    let complete = usage_complete && metadata_complete;

    let pack_paths = |kind: ProviderKind| {
        let mut seen = HashSet::new();
        store
            .env
            .providers
            .iter()
            .filter(|provider| provider.kind == kind)
            .map(|provider| provider.pack.path())
            .filter(|path| seen.insert(*path))
            .collect::<Vec<_>>()
    };
    let mut targets = Vec::new();
    for (target_path, key) in target_paths.iter().zip(&target_keys) {
        let resolution = resolve_asset(&store.env, target_path, false)?;
        let highest = resolution.candidates.iter().map(|c| c.provider).max();
        let winner = resolution.winner();
        let providers: Vec<Value> = resolution
            .candidates
            .iter()
            .map(|&candidate| {
                let pack_path = store.pack_path(candidate);
                let status = if resolution.status == Status::Ambiguous
                    && Some(candidate.provider) == highest
                {
                    "ambiguous"
                } else if Some(candidate) == winner {
                    "effective"
                } else {
                    "shadowed"
                };
                object!(
                    "packPath" => pack_path,
                    "filePath" => store.entry_name(candidate),
                    "providerKind" => store.kind(candidate),
                    "role" => if same_physical(pack_path, &target_pack) { "target" } else { "support" },
                    "status" => status,
                )
            })
            .collect();
        let mut users: Vec<&User> = users_by_target
            .get(key.as_str())
            .map(|users| users.list.iter().flatten().collect())
            .unwrap_or_default();
        users.sort_by(|a, b| collation::compare(a.key_text(), b.key_text()));
        let coverage = traversal.coverage.get(key);
        let unsupported = coverage.is_some_and(|coverage| coverage.unsupported);
        let target_complete = !unsupported
            && session.complete
            && !root_limit
            && index.complete
            && coverage.is_some_and(|coverage| coverage.complete);
        let status = if unsupported {
            "unsupported"
        } else if !users.is_empty() {
            "matched"
        } else if target_complete {
            "noMatch"
        } else {
            "incomplete"
        };
        let mut changed_path = object!(
            "status" => status,
            "complete" => target_complete,
            "walks" => coverage.map_or(0, |coverage| coverage.walks),
        );
        if let Some(reason) = coverage.and_then(|coverage| coverage.limit_reason.as_deref()) {
            changed_path.set("limitReason", reason);
        }
        targets.push(Target {
            head: object!(
                "targetPath" => target_path,
                "resolution" => match resolution.status {
                    Status::Found => "found",
                    Status::Missing => "missing",
                    Status::Ambiguous => "ambiguous",
                },
                "fileProviders" => providers,
                "complete" => target_complete && metadata_complete,
                "usageComplete" => target_complete,
                "metadataComplete" => metadata_complete,
                "changedPathCoverage" => changed_path,
            ),
            users,
        });
    }
    let matched_roots: usize = users_by_target
        .values()
        .flat_map(|users| users.list.iter().flatten())
        .map(|user| user.roots.len())
        .sum();
    let metadata_coverage = object!(
        "requested" => metadata_requested,
        "complete" => metadata_complete,
        "missingTables" => Value::strings(missing_tables),
        "diagnostics" => notes.metadata.0.clone(),
    );
    let mut budgets = Value::Obj(Vec::new());
    for key in [
        "maxDepth",
        "maxNodes",
        "maxEdges",
        "maxRoots",
        "maxWorkNodes",
        "maxWorkEdges",
        "maxScanSources",
        "maxIndexEdges",
    ] {
        budgets.set(key, count(request, key));
    }
    let coverage = object!(
        "scope" => object!(
            "unitKeys" => unit_keys.map_or(Value::Null, Value::strings),
            "rootGlob" => root_glob.map_or(Value::Null, Value::from),
            "packScope" => object!(
                "targetPack" => &target_pack,
                "modPackPaths" => Value::strings(pack_paths(ProviderKind::Mod)),
                "vanillaPackPaths" => Value::strings(pack_paths(ProviderKind::Vanilla)),
            ),
        ),
        "units" => object!(
            "total" => scan.total_units,
            "selected" => scan.selected_units,
            "scanned" => scan.scanned_units,
        ),
        "roots" => object!(
            "discovered" => discovered,
            "filtered" => filtered_count,
            "unique" => filtered_count,
            "selected" => selected_count,
            "scanned" => selected_count,
            "indexedSources" => index.scanned_sources,
        ),
        "budgets" => budgets,
        "unitVisualRoots" => filtered_count,
        "uniqueRoots" => filtered_count,
        "processedRoots" => selected_count,
        "matchedRoots" => matched_roots,
        "nodes" => selected_count,
        "edges" => index.edges(),
        "reversePathWalks" => traversal.walks,
        "maxWorkNodes" => count(request, "maxWorkNodes"),
        "maxWorkEdges" => count(request, "maxWorkEdges"),
    );
    let batch = target_paths.len() > 1 || given_many;
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let build = |paged: bool| {
        if batch {
            return object!(
                "packPath" => &target_pack,
                "targetPaths" => Value::strings(&target_paths),
                "complete" => complete,
                "usageComplete" => usage_complete,
                "metadataComplete" => metadata_complete,
                "metadataCoverage" => metadata_coverage.clone(),
                "coverage" => coverage.clone(),
                "usageDiagnostics" => notes.usage.0.clone(),
                "diagnostics" => notes.all.0.clone(),
                "totalTargets" => target_paths.len(),
                "targets" => targets
                    .iter()
                    .map(|target| target.value(offset, limit, paged))
                    .collect::<Vec<_>>(),
            );
        }
        let mut value = object!("packPath" => &target_pack);
        if let Some(Value::Obj(entries)) = targets
            .first()
            .map(|target| target.value(offset, limit, paged))
        {
            for (key, item) in entries {
                value.set(&key, item);
            }
        }
        value.set("complete", complete);
        value.set("usageComplete", usage_complete);
        value.set("metadataComplete", metadata_complete);
        value.set("metadataCoverage", metadata_coverage.clone());
        value.set("coverage", coverage.clone());
        value.set("usageDiagnostics", notes.usage.0.clone());
        value.set("diagnostics", notes.all.0.clone());
        value
    };
    let mut reported = None;
    if optional_text(request, "reportPath").is_some() {
        reported = report(context, request, &store.env.source_paths, &build(false))?;
    }
    let mut data = build(true);
    if let Some(path) = reported {
        data.set("reportPath", path);
    }
    Ok(Outcome {
        data,
        diagnostics: notes.all.0.clone(),
    })
}
