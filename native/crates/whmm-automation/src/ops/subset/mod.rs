//! `pack_subset` of `subset.ts`: the selected files and rows, with their reference closure, written as a new pack.
mod support;

use std::collections::HashSet;

use whmm_core::db::{rewrite_rows, RowCell};
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_raw_pack, PackType, PackWriteEntry, PackWriteMetadata};

use super::localization::environment_inputs;
use super::table::filter_table_rows;
use super::write::publish_pack;
use super::{count, flag, optional_text, page, publish, strings, text, Ordered, Outcome};
use crate::context::Context;
use crate::error::{fs_error, AutomationError, Code, Result};
use crate::object;
use crate::policy::{normalize_internal_pack_path, pack_file_path_key};
use crate::references::graph::{Builder, Options, Root};
use crate::references::rows::Session;
use crate::references::store::Store;
use crate::references::{prepare, resolve_asset, Candidate, ProviderKind, Status};
use crate::tables::load_packed_table;
use crate::value::Value;

use support::*;

pub(super) fn subset(context: &Context, request: &JsonObject) -> Result<Outcome> {
    let source_paths = strings(request, "sourcePackPaths");
    let explicit_order = match request.get("packPaths") {
        Some(Json::Arr(_)) => Some(strings(request, "packPaths")),
        _ => None,
    };
    let order = explicit_order
        .clone()
        .unwrap_or_else(|| source_paths.clone());
    let mut inputs = environment_inputs(request);
    inputs.mod_packs = order.clone();
    let store = Store::new(context, prepare(context, &inputs)?);
    let mut session = Session::new(&store);

    let canonical: Vec<String> = source_paths
        .iter()
        .map(|path| context.policy.assert_read_path(path))
        .collect::<Result<_>>()?;
    let mut source_keys = Vec::new();
    let mut sources = HashSet::new();
    for path in &canonical {
        let key = canonical_absolute(path);
        if sources.insert(key.clone()) {
            source_keys.push(key);
        }
    }
    // A pack listed as both vanilla and mod is found as a mod, the last one.
    let mut providers_by_path = std::collections::HashMap::new();
    for (position, provider) in store.env.providers.iter().enumerate() {
        providers_by_path.insert(canonical_absolute(provider.pack.path()), position);
    }
    let missing: Vec<&String> = source_keys
        .iter()
        .filter(|key| !providers_by_path.contains_key(*key))
        .collect();
    if !missing.is_empty() {
        return Err(AutomationError::with(
            Code::InvalidArgument,
            "Every sourcePackPath must occur in the complete packPaths list",
            object!("missingSourcePackPaths" => Value::strings(missing)),
        ));
    }
    if let Some(order) = &explicit_order {
        let complete: HashSet<String> = order
            .iter()
            .map(|path| Ok(canonical_absolute(&context.policy.assert_read_path(path)?)))
            .collect::<Result<_>>()?;
        let omitted: Vec<&String> = source_keys
            .iter()
            .filter(|key| !complete.contains(*key))
            .collect();
        if !omitted.is_empty() {
            return Err(AutomationError::with(
                Code::InvalidArgument,
                "packPaths is the complete mod load order and must contain every sourcePackPath",
                object!("omitted" => Value::strings(omitted)),
            ));
        }
    }
    let primary = canonical
        .first()
        .and_then(|path| providers_by_path.get(&canonical_absolute(path)))
        .copied()
        .filter(|&at| store.env.providers[at].kind == ProviderKind::Mod)
        .ok_or_else(|| {
            AutomationError::invalid("The first sourcePackPath could not be loaded as a mod pack")
        })?;

    let mut subset = Subset {
        store: &store,
        source_keys,
        sources,
        files: Ordered::new(),
    };
    let mut selected_rows: Ordered<SelectedRows> = Ordered::new();
    let mut selected_reasons: Ordered<Vec<&'static str>> = Ordered::new();
    let mut graph_roots = Vec::new();
    let mut selectors = Selectors::new(request);

    for provider in &store.env.providers {
        if provider.kind != ProviderKind::Mod || !subset.is_source(provider.pack.path()) {
            continue;
        }
        context.cancel.check()?;
        for (position, entry) in provider.pack.index().entries.iter().enumerate() {
            if position & 127 == 0 {
                context.cancel.check()?;
            }
            let key = pack_file_path_key(&entry.name);
            let found = selectors.reasons(&key)?;
            if found.is_empty() {
                continue;
            }
            let reasons = selected_reasons.entry(&key, Vec::new);
            for reason in found {
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
        }
    }

    for value in strings(request, "paths") {
        if !selected_reasons.contains(&pack_file_path_key(&normalize_internal_pack_path(value)?)) {
            return Err(AutomationError::new(
                Code::Validation,
                format!("Selected path was not found in sourcePackPaths: {value}"),
            ));
        }
    }

    for (key, reasons) in selected_reasons.iter() {
        context.cancel.check()?;
        let name = store
            .env
            .assets
            .get(key)
            .iter()
            .find(|&&c| subset.is_source(store.pack_path(c)))
            .map(|&c| store.entry_name(c));
        let Some(name) = name.filter(|name| !name.is_empty()) else {
            continue;
        };
        subset.select(name, &reasons.join(","))?;
    }

    for root in strings(request, "assetRoots") {
        context.cancel.check()?;
        let resolved = resolve_asset(&store.env, &normalize_internal_pack_path(root)?, true)?;
        if resolved.status != Status::Found {
            return Err(AutomationError::new(
                match resolved.status {
                    Status::Ambiguous => Code::Conflict,
                    _ => Code::Validation,
                },
                format!("Asset root could not be resolved: {root}"),
            ));
        }
        let key = subset.select(&resolved.path, "assetRoot")?;
        if let Some(selected) = subset.files.get(&key) {
            graph_roots.push(Root::Asset(
                store.entry_name(selected.candidate).to_string(),
            ));
        }
    }

    for selected in subset.files.values() {
        let name = store.entry_name(selected.candidate);
        if !is_db_path(name) {
            continue;
        }
        // The whole table is included raw even when it cannot be decoded; the diagnostics say so.
        if let Ok(rows) = session.exact_rows(name) {
            graph_roots.extend(rows.iter().cloned().map(Root::Row));
        }
        context.cancel.check()?;
    }

    if let Some(Json::Arr(items)) = request.get("rows") {
        for item in items {
            context.cancel.check()?;
            let Json::Obj(item) = item else { continue };
            let file_path = normalize_internal_pack_path(text(item, "filePath"))?;
            let filters = match item.get("where") {
                Some(Json::Arr(filters)) => filters.clone(),
                _ => Vec::new(),
            };
            let resolved = resolve_asset(&store.env, &file_path, false)?;
            let winner = resolved
                .winner()
                .filter(|_| resolved.status == Status::Found);
            let Some(winner) = winner else {
                return Err(AutomationError::new(
                    match resolved.status {
                        Status::Ambiguous => Code::Conflict,
                        _ => Code::Validation,
                    },
                    format!("DB table file could not be resolved: {file_path}"),
                ));
            };
            if !subset.is_source(store.pack_path(winner)) {
                return Err(AutomationError::with(
                    Code::Conflict,
                    format!(
                        "Selected DB file {file_path} is shadowed by a pack outside sourcePackPaths"
                    ),
                    object!("winner" => store.pack_path(winner)),
                ));
            }
            let rows = session.exact_rows(&resolved.path)?;
            let loaded;
            let fields = match rows.first() {
                Some(row) => &row.data.version.fields,
                None => {
                    loaded = load_packed_table(store.entry_name(winner), &store.payload(winner)?)?;
                    &loaded.version.fields
                }
            };
            if let Err(error) = filter_table_rows(fields, &[], &filters) {
                return Err(AutomationError::with(
                    Code::InvalidArgument,
                    error.message,
                    object!("filePath" => &file_path),
                ));
            }
            let matches = match rows.first() {
                Some(first) => {
                    filter_table_rows(&first.data.version.fields, &first.data.rows, &filters)?
                }
                None => Vec::new(),
            };
            if matches.is_empty() {
                return Err(AutomationError::new(
                    Code::Validation,
                    format!("No rows match selector in {file_path}"),
                ));
            }
            for at in matches {
                let row = &rows[at];
                let key = pack_file_path_key(store.entry_name(row.file));
                selected_rows
                    .entry(&key, || SelectedRows::new(row))
                    .add(row);
                graph_roots.push(Root::Row(row.clone()));
            }
        }
    }
    let explicit_rows: Vec<Value> = selected_rows
        .values()
        .map(|group| {
            let mut indexes: Vec<usize> = group.indexes.iter().copied().collect();
            indexes.sort_unstable();
            object!(
                "path" => store.entry_name(group.candidate),
                "provider" => store.pack_path(group.candidate),
                "rowIndexes" => indexes.into_iter().map(Value::from).collect::<Vec<_>>(),
            )
        })
        .collect();

    if subset.files.is_empty() && selected_rows.is_empty() {
        return Err(AutomationError::new(
            Code::Validation,
            "Subset selection matched no packed files or DB rows",
        ));
    }
    let closure = text(request, "closure");
    let mode = text(request, "mode");
    for selected in subset.files.values() {
        context.cancel.check()?;
        let name = store.entry_name(selected.candidate);
        if is_db_path(name) {
            continue;
        }
        let extension = path_ext(name);
        if closure != "none"
            || [
                "variantmeshdefinition",
                "wsmodel",
                "xml.material",
                "rigid_model_v2",
                "dds",
            ]
            .contains(&extension.as_str())
        {
            graph_roots.push(Root::Asset(name.to_string()));
        }
    }

    let graph = match graph_roots.is_empty() {
        true => empty_graph(&session),
        false => {
            let options = Options::new(closure == "transitive", 32, 10000, 50000);
            Builder::new(&mut session, options).build(&graph_roots)?
        }
    };

    for (key, _) in subset.files.iter() {
        selected_rows.remove(key);
    }
    let mut included_files = Ordered::new();
    for (key, selected) in subset.files.iter() {
        let mut selected = selected.clone();
        add_reason(&mut selected.reasons, "selected");
        included_files.entry(key, || selected);
    }
    let selected_files: Vec<Candidate> = subset.files.values().map(|f| f.candidate).collect();
    let mut included_rows: Ordered<SelectedRows> = Ordered::new();
    for (key, group) in selected_rows.iter() {
        included_rows.entry(key, || group.clone());
    }

    let mut lists = Lists {
        external: Vec::new(),
        unresolved: Vec::new(),
        unsupported: Vec::new(),
    };
    let include_vanilla = flag(request, "includeVanilla");
    let can_copy = |candidate: Candidate| {
        subset.is_source(store.pack_path(candidate))
            || (mode == "selfContained"
                && (store.provider(candidate).kind == ProviderKind::Mod || include_vanilla))
    };

    for (position, node) in graph.nodes.iter().enumerate() {
        if position & 127 == 0 {
            context.cancel.check()?;
        }
        let kind = string(&node.value, "type");
        let status = string(&node.value, "status");
        let provider_path = string(&node.value, "provider");
        if kind == "asset" && status == "found" && !provider_path.is_empty() {
            let found = providers_by_path
                .get(&canonical_absolute(&provider_path))
                .and_then(|&at| entry_of(&store, at, &pack_file_path_key(&node.path)));
            let Some(candidate) = found else {
                lists
                    .unresolved
                    .push(object!("path" => &node.path, "status" => "missing-provider"));
                continue;
            };
            let key = pack_file_path_key(store.entry_name(candidate));
            if included_files.contains(&key) || closure == "none" || !can_copy(candidate) {
                continue;
            }
            let shadowed = match node.value.get("shadowedCandidates") {
                Some(Value::Arr(items)) => items.clone(),
                _ => Vec::new(),
            };
            included_files.entry(&key, || SelectedFile {
                candidate,
                reasons: vec!["referenceClosure".to_string()],
                shadowed,
            });
        } else if kind == "db-row" && status == "found" {
            let Some(row) = graph.rows.get(&node.id) else {
                continue;
            };
            let key = pack_file_path_key(store.entry_name(row.file));
            if included_files.contains(&key)
                || included_rows
                    .get(&key)
                    .is_some_and(|group| group.indexes.contains(&row.row_index))
                || closure == "none"
                || !can_copy(row.file)
            {
                continue;
            }
            included_rows
                .entry(&key, || SelectedRows::new(row))
                .add(row);
        }
        if status == "missing" || status == "ambiguous" {
            lists.unresolved.push(object!(
                "path" => &node.path,
                "status" => &status,
                "candidates" => part(&node.value, "candidates").clone(),
            ));
        }
        let coverage = string(&node.value, "coverage");
        if status == "unsupported"
            || ["unsupportedInternals", "unsupportedType", "unreadable"]
                .contains(&coverage.as_str())
        {
            lists.unsupported.push(object!(
                "path" => &node.path,
                "status" => &status,
                "coverage" => part(&node.value, "coverage").clone(),
            ));
        }
    }

    let nodes_by_id: std::collections::HashMap<&str, usize> = graph
        .nodes
        .iter()
        .enumerate()
        .map(|(at, node)| (node.id.as_str(), at))
        .collect();
    for edge in &graph.edges {
        context.cancel.check()?;
        let Some(target) = nodes_by_id
            .get(edge.target.as_str())
            .map(|&at| &graph.nodes[at])
        else {
            continue;
        };
        let status = string(&target.value, "status");
        let mut record = object!("path" => &target.path, "relationship" => edge.relationship);
        if let Some(field) = edge.source_field.as_deref().filter(|f| !f.is_empty()) {
            record.set("sourceField", field);
        }
        if let Some(location) = edge.location.as_deref().filter(|l| !l.is_empty()) {
            record.set("location", location);
        }
        if let Some(conditional) = &edge.conditional {
            record.set("conditional", conditional.clone());
        }
        record.set("status", edge.status);
        for key in ["provider", "providerKind"] {
            let value = string(&target.value, key);
            if !value.is_empty() {
                record.set(key, value);
            }
        }
        if status == "missing" || status == "ambiguous" {
            let mut unresolved = record.clone();
            unresolved.set("candidates", part(&target.value, "candidates").clone());
            lists.unresolved.push(unresolved);
        }
        if status == "unsupported" {
            lists.unsupported.push(record.clone());
        }
        if status == "found" {
            let is_asset = string(&target.value, "type") == "asset";
            let row = match is_asset {
                true => None,
                false => graph.rows.get(&target.id),
            };
            let key = match row {
                Some(row) => pack_file_path_key(store.entry_name(row.file)),
                None => pack_file_path_key(&target.path),
            };
            let included = included_files.contains(&key)
                || (!is_asset
                    && row.is_some_and(|row| {
                        included_rows
                            .get(&key)
                            .is_some_and(|group| group.indexes.contains(&row.row_index))
                    }));
            if !included {
                lists.external.push(record);
            }
        }
    }
    deduplicate(&mut lists.external);
    deduplicate(&mut lists.unresolved);
    deduplicate(&mut lists.unsupported);

    let graph_diagnostics = &graph.diagnostics;
    let code_path = |value: &Value| (part(value, "path").clone(), part(value, "code").clone());
    let mut known: HashSet<(String, String)> = lists
        .unsupported
        .iter()
        .map(|value| {
            let (path, code) = code_path(value);
            (path.to_json(), code.to_json())
        })
        .collect();
    for item in graph_diagnostics {
        context.cancel.check()?;
        let code = string(item, "code");
        let record = || {
            object!(
                "code" => part(item, "code").clone(),
                "path" => part(item, "path").clone(),
                "message" => part(item, "message").clone(),
            )
        };
        if code.starts_with("UNSUPPORTED") {
            let (path, code) = code_path(item);
            if known.insert((path.to_json(), code.to_json())) {
                lists.unsupported.push(record());
            }
        }
        if [
            "MISSING_ASSET",
            "AMBIGUOUS_ASSET",
            "MISSING_DB_REFERENCE",
            "AMBIGUOUS_DB_REFERENCE",
        ]
        .contains(&code.as_str())
        {
            lists.unresolved.push(record());
        }
    }

    let strict = flag(request, "strict");
    let Lists {
        external,
        unresolved,
        unsupported,
    } = lists;
    if strict && closure != "none" && !graph.complete {
        return Err(AutomationError::with(
            Code::Validation,
            "Strict subset closure is incomplete; no output pack was published",
            object!(
                "diagnostics" => graph_diagnostics.clone(),
                "unresolved" => unresolved,
                "unsupported" => unsupported,
            ),
        ));
    }
    if strict && mode == "selfContained" && closure != "transitive" {
        return Err(AutomationError::new(
            Code::Validation,
            "Strict self-contained output requires transitive closure",
        ));
    }
    if strict
        && mode == "selfContained"
        && !(external.is_empty() && unresolved.is_empty() && unsupported.is_empty())
    {
        return Err(AutomationError::with(
            Code::Validation,
            "Strict self-contained subset has external, unresolved, or unsupported dependencies",
            object!(
                "external" => external,
                "unresolved" => unresolved,
                "unsupported" => unsupported,
            ),
        ));
    }

    let mut entries: Vec<PackWriteEntry> = Vec::new();
    let mut expected: Vec<Expected> = Vec::new();
    for selected in included_files.values() {
        context.cancel.check()?;
        let provider = store.provider(selected.candidate);
        let key = pack_file_path_key(store.entry_name(selected.candidate));
        included_rows.remove(&key);
        let mut entry = PackWriteEntry::from_index_entry(
            provider.pack.index(),
            selected.candidate.entry as usize,
        );
        entry.file_name_hash = None;
        entries.push(entry);
        expected.push(Expected::Source(selected.candidate));
    }
    for group in included_rows.values() {
        context.cancel.check()?;
        if group.rows.is_empty() {
            continue;
        }
        let name = store.entry_name(group.candidate);
        let payload = store.payload(group.candidate)?;
        let loaded = load_packed_table(name, &payload)?;
        if loaded.is_loc {
            return Err(AutomationError::new(
                Code::Validation,
                format!("Selected DB file is a localization table: {name}"),
            ));
        }
        let mut indexes: Vec<usize> = group.indexes.iter().copied().collect();
        indexes.sort_unstable();
        let rows = indexes
            .into_iter()
            .map(|index| {
                let row = loaded.parsed.rows.get(index).ok_or_else(|| {
                    AutomationError::new(
                        Code::Validation,
                        format!("Selected DB row index {index} is outside {name}"),
                    )
                })?;
                Ok(row
                    .iter()
                    .map(|cell| RowCell::Original(cell.range.clone()))
                    .collect())
            })
            .collect::<Result<Vec<Vec<RowCell>>>>()?;
        let bytes = rewrite_rows(&payload, &loaded.parsed, &loaded.version, &rows)
            .map_err(|e| AutomationError::new(Code::Internal, e.0))?;
        expected.push(Expected::Bytes(entries.len()));
        entries.push(PackWriteEntry::buffer(name, bytes, false));
    }
    assert_unique_entries(&entries)?;
    if entries.is_empty() {
        return Err(AutomationError::new(
            Code::Validation,
            "Subset selection produced no output files",
        ));
    }

    let primary = store.env.providers[primary].pack.index();
    let mut dependencies: Vec<String> = Vec::new();
    let external_mods = external
        .iter()
        .filter(|entry| string(entry, "providerKind") == "mod")
        .map(|entry| {
            std::path::Path::new(&string(entry, "provider"))
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        });
    for name in primary.dependencies.iter().cloned().chain(external_mods) {
        if !dependencies.contains(&name) {
            dependencies.push(name);
        }
    }
    let byte_mask = primary.header.byte_mask & !0x40;
    let pack_type = match primary.header.byte_mask & 0x7 {
        4 => PackType::Movie,
        _ => PackType::Mod,
    };
    let metadata = PackWriteMetadata {
        game: PackGame::Wh3,
        byte_mask,
        ref_file_count: i64::from(primary.header.ref_file_count),
        header_buffer: primary.header.header_buffer,
        dependencies: dependencies.clone(),
        dependency_bytes: (dependencies == primary.dependencies)
            .then(|| primary.dependency_bytes.clone()),
        trailing_bytes: Some(primary.trailing_bytes.clone()),
        pack_type: Some(pack_type),
    };

    let preflight = |path: Option<&str>| -> Result<()> {
        let Some(path) = path else { return Ok(()) };
        let canonical = context
            .policy
            .assert_output_distinct_from_sources(path, &store.env.source_paths)?;
        match std::fs::metadata(&canonical) {
            Ok(_) => Err(AutomationError::with(
                Code::Conflict,
                format!("Output already exists: {path}"),
                object!("path" => path),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(fs_error(&error, "stat", &canonical)),
        }
    };
    preflight(optional_text(request, "manifestPath"))?;
    preflight(optional_text(request, "reportPath"))?;

    let output = publish_pack(
        context,
        text(request, "outputPath"),
        flag(request, "overwrite"),
        &store.env.source_paths,
        |path| write_raw_pack(path, &entries, &metadata),
        |path| {
            validate_output(
                context,
                &store,
                path,
                &entries,
                &expected,
                &dependencies,
                &primary.trailing_bytes,
            )
        },
    )?;

    let included_manifest: Vec<Value> = included_files
        .values()
        .map(|selected| {
            let c = selected.candidate;
            let entry = &store.provider(c).pack.index().entries[c.entry as usize];
            let mut value = object!(
                "path" => &entry.name,
                "provider" => store.pack_path(c),
                "providerKind" => store.kind(c),
                "storedSize" => entry.file_size,
                "compressed" => entry.is_compressed,
                "reasons" => Value::strings(&selected.reasons),
            );
            if !selected.shadowed.is_empty() {
                value.set("shadowedCandidates", selected.shadowed.clone());
            }
            value
        })
        .collect();
    let mut input_rows = 0;
    let row_manifest: Vec<Value> = included_rows
        .values()
        .map(|group| {
            let mut rows = group.rows.clone();
            rows.sort_by_key(|row| row.row_index);
            input_rows += rows.len();
            let rows: Vec<Value> = rows
                .iter()
                .map(|row| object!("rowIndex" => row.row_index, "key" => Value::Obj(row.keys())))
                .collect();
            object!(
                "path" => store.entry_name(group.candidate),
                "provider" => store.pack_path(group.candidate),
                "providerKind" => store.kind(group.candidate),
                "rows" => rows,
            )
        })
        .collect();
    let self_contained = mode == "selfContained"
        && closure == "transitive"
        && graph.complete
        && external.is_empty()
        && unresolved.is_empty()
        && unsupported.is_empty();
    let explicit_files: Vec<Value> = selected_files
        .iter()
        .map(|&c| object!("path" => store.entry_name(c), "provider" => store.pack_path(c)))
        .collect();
    let vanilla: Vec<&str> = store
        .env
        .providers
        .iter()
        .filter(|p| p.kind == ProviderKind::Vanilla)
        .map(|p| p.pack.path())
        .collect();
    let requested = |key: &str| request.get(key).map_or(Value::Arr(Vec::new()), Value::from);

    // The manifest with its lists as they are, or as pages for the response.
    let manifest = |list: &dyn Fn(Vec<Value>) -> Value| {
        object!(
            "sourcePackPaths" => Value::strings(&source_paths),
            "packPaths" => Value::strings(&order),
            "vanillaPackPaths" => Value::strings(&vanilla),
            "closure" => closure,
            "mode" => mode,
            "roots" => object!(
                "explicitFiles" => list(explicit_files.clone()),
                "explicitRows" => list(explicit_rows.clone()),
                "assetRoots" => requested("assetRoots"),
                "rowSelectors" => requested("rows"),
                "graphRoots" => list(graph.roots.iter().map(Value::from).collect()),
            ),
            "includedFiles" => list(included_manifest.clone()),
            "includedRows" => list(row_manifest.clone()),
            "externalDependencies" => list(external.clone()),
            "dependenciesCopied" => Value::strings(&dependencies),
            "unresolved" => list(unresolved.clone()),
            "unsupported" => list(unsupported.clone()),
            "diagnostics" => list(graph_diagnostics.clone()),
            "coverage" => graph.coverage.clone(),
            "selfContained" => self_contained,
            "conflicts" => Value::Arr(Vec::new()),
            "outputPath" => &output,
        )
    };
    let full = manifest(&Value::Arr);
    let mut report = object!(
        "outputPath" => &output,
        "inputFiles" => included_manifest.len(),
        "inputRows" => input_rows,
        "fileCount" => entries.len(),
        "closure" => closure,
        "mode" => mode,
        "complete" => graph.complete,
        "selfContained" => self_contained,
        "manifest" => full.clone(),
    );
    let mut output_sources = store.env.source_paths.clone();
    output_sources.push(output.clone());
    let write_json = |path: Option<&str>, value: &Value| -> Result<Option<String>> {
        let Some(path) = path else { return Ok(None) };
        let body = format!("{}\n", value.to_json_pretty());
        publish(context, path, false, &output_sources, body.as_bytes()).map(Some)
    };
    let manifest_path = write_json(optional_text(request, "manifestPath"), &full)?;
    let report_path = write_json(optional_text(request, "reportPath"), &report)?;
    let (offset, limit) = (count(request, "offset"), count(request, "limit"));
    let preview = manifest(&|items| {
        let mut value = Value::Obj(Vec::new());
        page(&mut value, items, offset, limit);
        value
    });
    report.set("manifest", preview);
    if let Some(path) = manifest_path {
        report.set("manifestPath", path);
    }
    if let Some(path) = report_path {
        report.set("reportPath", path);
    }
    Ok(Outcome {
        data: report,
        diagnostics: graph_diagnostics.iter().take(1000).cloned().collect(),
    })
}
