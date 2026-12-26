//! `createIncomingVisualReferenceIndex` of `graphUsers.ts`: for each effective asset, the assets that refer to it, and
//! the walk from a changed path back to the unit visual roots. Sources are read in parallel and taken in Node's order.
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use rayon::prelude::*;

use whmm_core::collation;
use whmm_features::visuals::dependencies::get_supported_visual_dependency_extension;

use super::rows::{diagnostic, Session};
use super::store::{is_fatal, ModelError, ModelMeta, Store};
use super::visual_roots::UnitRoot;
use super::xml::Extraction;
use super::{is_ambiguous, resolve_asset, winner_of, Candidate, Resolution, Status};
use crate::context::Progress;
use crate::error::{Code, Result};
use crate::object;
use crate::policy::pack_file_path_key;
use crate::value::Value;

const BATCH: usize = 512;

/// `getSupportedVisualDependencyExtension`.
pub fn dependency_extension(path: &str) -> Option<&'static str> {
    get_supported_visual_dependency_extension(path).map(|extension| extension.as_str())
}

fn is_source(extension: &str) -> bool {
    matches!(
        extension,
        "variantmeshdefinition" | "wsmodel" | "xml.material" | "rigid_model_v2"
    )
}

struct Edge {
    source_path: String,
    target_path: String,
    source_key: String,
    source_provider: Value,
    target_provider: Value,
    details: Vec<Value>,
    /// Relationship, location and condition of each detail.
    detail_keys: HashSet<String>,
}

pub struct Limits {
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_edges: usize,
    pub max_work_nodes: Option<usize>,
    pub max_work_edges: Option<usize>,
}

#[derive(Clone)]
pub struct RootMatch {
    /// The position of the root in the list given to [`IncomingIndex::find_many`].
    pub root: usize,
    pub chain: Vec<Value>,
}

#[derive(Default)]
pub struct PathCoverage {
    pub complete: bool,
    pub walks: usize,
    pub unsupported: bool,
    pub limit_reason: Option<String>,
}

pub struct Traversal {
    /// By path key.
    pub matches: HashMap<String, Vec<RootMatch>>,
    pub coverage: HashMap<String, PathCoverage>,
    /// The path keys, in the order of the request.
    pub seeds: Vec<String>,
    pub walks: usize,
}

pub struct IncomingIndex {
    pub complete: bool,
    pub scanned_sources: usize,
    pub diagnostics: Vec<Value>,
    edges: Vec<Edge>,
    incoming: HashMap<String, Vec<usize>>,
}

struct Builder {
    index: IncomingIndex,
    edge_by_pair: HashMap<(String, String), usize>,
    diagnostic_keys: HashSet<String>,
    resolutions: HashMap<String, Rc<Resolution>>,
    requested_dds: HashSet<String>,
    max_edges: usize,
    edge_limit_hit: bool,
}

impl Builder {
    fn note(&mut self, code: &str, message: &str, path: Option<&str>) {
        self.index.complete = false;
        let signature = format!("{code}\0{}\0{message}", path.unwrap_or_default());
        if self.diagnostic_keys.insert(signature) {
            self.index.diagnostics.push(diagnostic(code, message, path));
        }
    }

    /// `detail`: what makes this detail the same as another, then the object of the result.
    fn add(
        &mut self,
        store: &Store,
        source: Candidate,
        path: &str,
        dds: bool,
        detail: impl FnOnce() -> (String, Value),
    ) -> Result<()> {
        let requested = pack_file_path_key(path);
        // DDS files are terminal dependencies: only edges that can answer the request are kept.
        if dds && !self.requested_dds.contains(&requested) {
            return Ok(());
        }
        let resolution = match self.resolutions.get(&requested) {
            Some(resolution) => resolution.clone(),
            None => {
                let resolution = match resolve_asset(&store.env, path, false) {
                    Ok(resolution) => Rc::new(resolution),
                    // A path that names no packed file cannot reach a target.
                    Err(error) if error.code == Code::InvalidArgument => return Ok(()),
                    Err(error) => return Err(error),
                };
                self.resolutions.insert(requested, resolution.clone());
                resolution
            }
        };
        if resolution.status == Status::Ambiguous {
            self.note(
                "INCOMING_REFERENCE_TARGET_AMBIGUOUS",
                &format!("Multiple effective entries provide {}", resolution.path),
                Some(&resolution.path),
            );
            return Ok(());
        }
        let (Status::Found, Some(winner)) = (resolution.status, resolution.winner()) else {
            return Ok(());
        };
        let source_path = store.entry_name(source);
        let source_key = pack_file_path_key(source_path);
        let pair = (source_key.clone(), resolution.key.clone());
        let edge = match self.edge_by_pair.get(&pair) {
            Some(&edge) => edge,
            None => {
                if self.edge_by_pair.len() >= self.max_edges {
                    self.edge_limit_hit = true;
                    return Ok(());
                }
                let provider =
                    |c| object!("packPath" => store.pack_path(c), "providerKind" => store.kind(c));
                let edge = self.index.edges.len();
                self.index.edges.push(Edge {
                    source_path: source_path.to_string(),
                    target_path: resolution.path.clone(),
                    source_key,
                    source_provider: provider(source),
                    target_provider: provider(winner),
                    details: Vec::new(),
                    detail_keys: HashSet::new(),
                });
                self.edge_by_pair.insert(pair, edge);
                self.index
                    .incoming
                    .entry(resolution.key.clone())
                    .or_default()
                    .push(edge);
                edge
            }
        };
        let (key, value) = detail();
        let edge = &mut self.index.edges[edge];
        if edge.detail_keys.insert(key) {
            edge.details.push(value);
        }
        Ok(())
    }

    fn add_extraction(
        &mut self,
        store: &Store,
        source: Candidate,
        extraction: &Extraction,
    ) -> Result<()> {
        for reference in &extraction.references {
            let dds = reference.extension == "dds";
            self.add(store, source, &reference.path, dds, || {
                let conditional = reference.conditional.as_ref().map(|c| c.value());
                let key = format!(
                    "{}\0{}\0{}",
                    reference.relationship(),
                    reference.location,
                    conditional.as_ref().map(Value::to_json).unwrap_or_default()
                );
                let mut value = object!(
                    "path" => &reference.path,
                    "extension" => reference.extension,
                    "location" => &reference.location,
                    "sourceField" => &reference.source_field,
                    "relationship" => reference.relationship(),
                );
                if let Some(conditional) = conditional {
                    value.set("conditional", conditional);
                }
                (key, value)
            })?;
        }
        Ok(())
    }

    fn add_model(&mut self, store: &Store, source: Candidate, model: &ModelMeta) -> Result<()> {
        for (lod_index, parts) in &model.lods {
            for part in parts {
                let textures = match (&part.unsupported_reason, &part.textures) {
                    (None, Some(textures)) => textures,
                    _ => {
                        self.note(
                            "INCOMING_REFERENCE_RMV2_PART_INCOMPLETE",
                            &format!(
                                "LOD {} part {} has unsupported texture coverage",
                                part.lod_index, part.part_index
                            ),
                            Some(store.entry_name(source)),
                        );
                        continue;
                    }
                };
                for (slot, texture) in textures.iter().enumerate() {
                    if texture.path.trim().is_empty() {
                        continue;
                    }
                    self.add(store, source, &texture.path, true, || {
                        let location =
                            format!("lod[{lod_index}]/part[{}]/texture[{slot}]", part.part_index);
                        let key = format!("texture\0{location}\0");
                        let value = object!(
                            "path" => &texture.path,
                            "extension" => "dds",
                            "relationship" => "texture",
                            "sourceField" => texture.type_name.unwrap_or("texturePath"),
                            "location" => location,
                        );
                        (key, value)
                    })?;
                }
            }
        }
        Ok(())
    }
}

enum Read {
    Model(std::result::Result<Arc<ModelMeta>, ModelError>),
    Xml(Result<Arc<Extraction>>),
}

pub fn create(
    session: &Session,
    targets: &[String],
    max_sources: usize,
    max_index_edges: usize,
) -> Result<IncomingIndex> {
    let store = session.store;
    let context = store.context;
    let has_non_dds = targets
        .iter()
        .any(|target| dependency_extension(target).is_some_and(is_source));
    let dds: Vec<&String> = targets
        .iter()
        .filter(|target| dependency_extension(target) == Some("dds"))
        .collect();
    let mut builder = Builder {
        index: IncomingIndex {
            complete: true,
            scanned_sources: 0,
            diagnostics: Vec::new(),
            edges: Vec::new(),
            incoming: HashMap::new(),
        },
        edge_by_pair: HashMap::new(),
        diagnostic_keys: HashSet::new(),
        resolutions: HashMap::new(),
        requested_dds: dds
            .iter()
            .map(|target| pack_file_path_key(target))
            .collect(),
        max_edges: max_index_edges,
        edge_limit_hit: false,
    };
    let mut needs_textures = false;
    for target in dds {
        let resolution = Rc::new(resolve_asset(&store.env, target, false)?);
        builder
            .resolutions
            .insert(pack_file_path_key(target), resolution.clone());
        if resolution.status == Status::Missing {
            continue;
        }
        needs_textures = true;
        if resolution.status == Status::Ambiguous {
            builder.note(
                "INCOMING_REFERENCE_TARGET_AMBIGUOUS",
                &format!("Multiple effective entries provide {}", resolution.path),
                Some(&resolution.path),
            );
        }
    }
    let wanted = |extension: &str| match extension {
        "variantmeshdefinition" | "wsmodel" | "xml.material" => has_non_dds || needs_textures,
        "rigid_model_v2" => needs_textures,
        _ => false,
    };

    let mut sources: Vec<(&str, &'static str, Candidate)> = Vec::new();
    for (key, candidates) in store.env.assets.iter() {
        let Some(extension) = dependency_extension(key).filter(|e| wanted(e)) else {
            continue;
        };
        let Some(winner) = winner_of(candidates) else {
            continue;
        };
        if is_ambiguous(candidates) {
            builder.note(
                "INCOMING_REFERENCE_SOURCE_AMBIGUOUS",
                "An effective visual source path is duplicated in its winning pack",
                Some(store.entry_name(winner)),
            );
            continue;
        }
        sources.push((key, extension, winner));
    }
    // Target and supporting mod sources come before the much larger vanilla set.
    sources.sort_by(|left, right| {
        right
            .2
            .provider
            .cmp(&left.2.provider)
            .then_with(|| collation::compare(left.0, right.0))
    });
    let total = sources.len();
    let report = |builder: &Builder| {
        let scanned = builder.index.scanned_sources;
        if let Some(progress) = &context.progress {
            progress(&Progress {
                stage: "indexing".into(),
                completed: Some(scanned as u64),
                total: Some(total as u64),
                edges: Some(builder.edge_by_pair.len() as u64),
                message: Some(format!("Indexed {scanned} visual sources")),
                ..Default::default()
            });
        }
    };

    'batches: for (number, batch) in sources.chunks(BATCH).enumerate() {
        let left = max_sources.saturating_sub(builder.index.scanned_sources);
        let read: Vec<Read> = batch[..batch.len().min(left)]
            .par_iter()
            .map(|&(_, extension, source)| match extension {
                "rigid_model_v2" => Read::Model(store.scan_model(source)),
                _ => Read::Xml(store.scan_extraction(source)),
            })
            .collect();
        let mut read = read.into_iter();
        for &(_, extension, source) in batch {
            session.check()?;
            if builder.index.scanned_sources >= max_sources {
                builder.note(
                    "INCOMING_REFERENCE_SOURCE_LIMIT",
                    &format!("Incoming visual indexing reached maxSources ({max_sources})"),
                    None,
                );
                break 'batches;
            }
            builder.index.scanned_sources += 1;
            let name = store.entry_name(source);
            let unreadable = match extension {
                "rigid_model_v2" => "INCOMING_REFERENCE_RMV2_UNREADABLE",
                _ => "INCOMING_REFERENCE_XML_UNREADABLE",
            };
            let added = match read.next() {
                Some(Read::Model(Ok(model))) => builder.add_model(store, source, &model),
                Some(Read::Model(Err(ModelError::Codec(error)))) => {
                    builder.note(unreadable, &error.message, Some(name));
                    Ok(())
                }
                Some(Read::Model(Err(ModelError::Other(error)))) => Err(error),
                Some(Read::Xml(Ok(extraction))) => match &extraction.error {
                    // An unreadable document skips the edge limit check and the progress line below.
                    Some(error) => {
                        builder.note(unreadable, error, Some(name));
                        continue;
                    }
                    None => builder.add_extraction(store, source, &extraction),
                },
                Some(Read::Xml(Err(error))) => Err(error),
                None => Ok(()),
            };
            if let Err(error) = added {
                if is_fatal(&error) {
                    return Err(error);
                }
                builder.note(unreadable, &error.message, Some(name));
            }
            if builder.edge_limit_hit {
                builder.note(
                    "INCOMING_REFERENCE_EDGE_LIMIT",
                    &format!("Incoming visual indexing reached maxIndexEdges ({max_index_edges})"),
                    None,
                );
                break 'batches;
            }
            if builder.index.scanned_sources & 255 == 0 {
                report(&builder);
            }
        }
        // The sources are in provider order, so the packs before the next batch's first one are done.
        let next = sources
            .get((number + 1) * BATCH)
            .map(|source| source.2.provider);
        let mut done: Vec<u32> = batch.iter().map(|source| source.2.provider).collect();
        done.dedup();
        for provider in done {
            if Some(provider) != next {
                store.release_references(provider)?;
            }
        }
    }
    report(&builder);
    Ok(builder.index)
}

/// The edges of a path walked backwards, the last one added first.
struct Trail {
    edge: usize,
    previous: Option<Rc<Trail>>,
}

struct State {
    seed: usize,
    current: String,
    trail: Option<Rc<Trail>>,
    depth: usize,
}

#[derive(Default)]
struct Seed {
    visited: HashSet<String>,
    pending: usize,
    walks: usize,
    edges: usize,
    incomplete: Option<String>,
    signatures: HashSet<(usize, Vec<usize>)>,
    matches: Vec<RootMatch>,
}

struct Walk {
    queue: Vec<State>,
    seeds: Vec<Seed>,
    work_nodes: usize,
    max_work_nodes: usize,
    work_limit: Option<String>,
}

impl Walk {
    fn add(&mut self, seed: usize, current: &str, trail: Option<Rc<Trail>>, depth: usize) {
        let record = &mut self.seeds[seed];
        if record.visited.contains(current) {
            return;
        }
        if self.work_nodes >= self.max_work_nodes {
            let reason = format!("maxWorkNodes ({})", self.max_work_nodes);
            record.incomplete = Some(reason.clone());
            self.work_limit = Some(reason);
            return;
        }
        record.visited.insert(current.to_string());
        record.pending += 1;
        self.work_nodes += 1;
        self.queue.push(State {
            seed,
            current: current.to_string(),
            trail,
            depth,
        });
    }
}

impl IncomingIndex {
    pub fn edges(&self) -> usize {
        self.edges.len()
    }

    fn chain_link(&self, edge: usize) -> Value {
        let edge = &self.edges[edge];
        let detail = edge.details.first();
        let part = |key: &str| {
            detail
                .and_then(|d| d.get(key))
                .cloned()
                .unwrap_or(Value::Undefined)
        };
        object!(
            "from" => &edge.source_path,
            "to" => &edge.target_path,
            "fromProvider" => edge.source_provider.clone(),
            "toProvider" => edge.target_provider.clone(),
            "relationship" => part("relationship"),
            "sourceField" => part("sourceField"),
            "location" => part("location"),
            "conditional" => part("conditional"),
            "references" => edge.details.clone(),
        )
    }

    /// `findMany`.
    pub fn find_many(
        &self,
        session: &Session,
        targets: &[String],
        roots: &[UnitRoot],
        limits: &Limits,
    ) -> Result<Traversal> {
        let mut roots_by_path: HashMap<String, Vec<usize>> = HashMap::new();
        for (position, root) in roots.iter().enumerate() {
            roots_by_path
                .entry(pack_file_path_key(&root.path))
                .or_default()
                .push(position);
        }
        // Each path once, with its last spelling.
        let mut keys: Vec<String> = Vec::new();
        let mut spellings: HashMap<String, &str> = HashMap::new();
        for target in targets {
            let key = pack_file_path_key(target);
            if spellings.insert(key.clone(), target).is_none() {
                keys.push(key);
            }
        }
        // Roots that are the same but for their evidence give one match.
        let mut identities: HashMap<String, usize> = HashMap::new();
        let identity: Vec<usize> = roots
            .iter()
            .map(|root| {
                let key = root.identity().to_json();
                let next = identities.len();
                *identities.entry(key).or_insert(next)
            })
            .collect();

        let max_work_edges = limits.max_work_edges.unwrap_or(usize::MAX);
        let mut walk = Walk {
            queue: Vec::new(),
            seeds: keys.iter().map(|_| Seed::default()).collect(),
            work_nodes: 0,
            max_work_nodes: limits.max_work_nodes.unwrap_or(usize::MAX),
            work_limit: None,
        };
        let mut work_edges = 0;
        for (seed, key) in keys.iter().enumerate() {
            walk.add(seed, key, None, 0);
        }
        let mut cursor = 0;
        while cursor < walk.queue.len() && walk.work_limit.is_none() {
            session.check()?;
            let state = &walk.queue[cursor];
            let (seed, depth) = (state.seed, state.depth);
            let (current, trail) = (state.current.clone(), state.trail.clone());
            cursor += 1;
            let record = &mut walk.seeds[seed];
            record.pending = record.pending.saturating_sub(1);
            record.walks += 1;
            for &root in roots_by_path.get(&current).map_or(&[][..], Vec::as_slice) {
                let mut edges = Vec::new();
                let mut link = trail.as_deref();
                while let Some(step) = link {
                    edges.push(step.edge);
                    link = step.previous.as_deref();
                }
                if record.signatures.insert((identity[root], edges.clone())) {
                    let chain = edges.iter().map(|&edge| self.chain_link(edge)).collect();
                    record.matches.push(RootMatch { root, chain });
                }
            }
            let incoming = self.incoming.get(&current).map_or(&[][..], Vec::as_slice);
            let unvisited = incoming.iter().any(|&edge| {
                !walk.seeds[seed]
                    .visited
                    .contains(&self.edges[edge].source_key)
            });
            if depth >= limits.max_depth && unvisited {
                walk.seeds[seed].incomplete = Some(format!("maxDepth ({})", limits.max_depth));
                continue;
            }
            for &edge in incoming {
                let source = &self.edges[edge].source_key;
                let record = &mut walk.seeds[seed];
                if record.visited.contains(source) {
                    continue;
                }
                if record.edges >= limits.max_edges {
                    record.incomplete = Some(format!("maxEdges ({})", limits.max_edges));
                    break;
                }
                if work_edges >= max_work_edges {
                    let reason = format!("maxWorkEdges ({max_work_edges})");
                    record.incomplete = Some(reason.clone());
                    walk.work_limit = Some(reason);
                    break;
                }
                if record.visited.len() >= limits.max_nodes {
                    record.incomplete = Some(format!("maxNodes ({})", limits.max_nodes));
                    break;
                }
                let next = Some(Rc::new(Trail {
                    edge,
                    previous: trail.clone(),
                }));
                walk.add(seed, source, next, depth + 1);
                let record = &mut walk.seeds[seed];
                if !record.visited.contains(source) {
                    break;
                }
                record.edges += 1;
                work_edges += 1;
            }
        }
        let work_limit = walk.work_limit.clone();
        let mut matches = HashMap::new();
        let mut coverage = HashMap::new();
        for (key, mut seed) in keys.iter().zip(walk.seeds) {
            if seed.pending > 0 && seed.incomplete.is_none() {
                seed.incomplete = Some(
                    work_limit
                        .clone()
                        .unwrap_or_else(|| format!("maxEdges ({})", limits.max_edges)),
                );
            }
            let unsupported =
                !dependency_extension(key).is_some_and(|e| e == "dds" || is_source(e));
            let limit_reason = match unsupported {
                true => Some("unsupported target extension".to_string()),
                false => seed
                    .incomplete
                    .clone()
                    .or_else(|| (!self.complete).then(|| "incoming index incomplete".to_string())),
            };
            coverage.insert(
                key.clone(),
                PathCoverage {
                    complete: !unsupported
                        && self.complete
                        && seed.incomplete.is_none()
                        && seed.pending == 0,
                    walks: seed.walks,
                    unsupported,
                    limit_reason,
                },
            );
            matches.insert(key.clone(), seed.matches);
        }
        if let Some(progress) = &session.store.context.progress {
            progress(&Progress {
                stage: "traversal".into(),
                completed: Some(keys.len() as u64),
                total: Some(keys.len() as u64),
                paths: Some(keys.len() as u64),
                edges: Some(work_edges as u64),
                message: Some(format!("Traversed {} changed paths", keys.len())),
                ..Default::default()
            });
        }
        Ok(Traversal {
            matches,
            coverage,
            seeds: keys,
            walks: work_edges,
        })
    }
}
