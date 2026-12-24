//! The two load orders of an analysis: their unit roots and the walks from the changed assets back to them.
use std::collections::HashMap;

use whmm_core::json::JsonObject;

use crate::context::{Context, Progress};
use crate::error::Result;
use crate::object;
use crate::ops::count;
use crate::references::incoming::{self, IncomingIndex, Limits, Traversal};
use crate::references::rows::{diagnostic, Session};
use crate::references::store::Store;
use crate::references::visual_roots::{self, UnitRoot};
use crate::references::{resolve_asset, ProviderKind};

use super::{add, Units};

/// One of the two load orders.
pub(super) struct Side<'s, 'a> {
    pub(super) session: Session<'s, 'a>,
    /// The roots the traversal uses.
    pub(super) roots: Vec<UnitRoot>,
    pub(super) total_roots: usize,
    pub(super) root_limit: bool,
    pub(super) scan_complete: bool,
    pub(super) index: Option<IncomingIndex>,
    pub(super) traversal: Option<Traversal>,
}

impl Side<'_, '_> {
    pub(super) fn index_complete(&self) -> bool {
        self.index.as_ref().is_none_or(|index| index.complete)
    }
    pub(super) fn walks(&self) -> usize {
        self.traversal.as_ref().map_or(0, |t| t.walks)
    }
    pub(super) fn coverage_complete(&self) -> bool {
        self.traversal
            .as_ref()
            .is_none_or(|t| t.coverage.values().all(|c| c.complete))
    }
}

pub(super) fn physical(path: &str) -> String {
    let resolved = crate::policy::resolve(path);
    match cfg!(windows) {
        true => resolved.to_lowercase(),
        false => resolved,
    }
}

/// The roots whose asset the changed pack provides come first, then other mods', then the game's.
pub(super) fn prioritized(
    session: &Session,
    roots: Vec<UnitRoot>,
    target: &str,
) -> Result<Vec<UnitRoot>> {
    let target = physical(target);
    let env = &session.store.env;
    let mut ranks: HashMap<String, u8> = HashMap::new();
    let mut ranked = Vec::with_capacity(roots.len());
    for root in roots {
        session.check()?;
        let rank = match ranks.get(&root.path) {
            Some(&rank) => rank,
            None => {
                let rank = match resolve_asset(env, &root.path, false)?.winner() {
                    Some(winner) => {
                        let provider = &env.providers[winner.provider as usize];
                        if physical(provider.pack.path()) == target {
                            0
                        } else if provider.kind == ProviderKind::Mod {
                            1
                        } else {
                            2
                        }
                    }
                    None => 3,
                };
                ranks.insert(root.path.clone(), rank);
                rank
            }
        };
        ranked.push((rank, root));
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    Ok(ranked.into_iter().map(|(_, root)| root).collect())
}

pub(super) fn discover<'s, 'a>(
    store: &'s Store<'a>,
    target: &str,
    max_roots: usize,
    message: &str,
) -> Result<Side<'s, 'a>> {
    let mut session = Session::new(store);
    let scan = visual_roots::collect(&mut session, None)?;
    let total_roots = scan.roots.len();
    let mut roots = prioritized(&session, scan.roots, target)?;
    roots.truncate(max_roots);
    let root_limit = total_roots > max_roots;
    if root_limit {
        session.complete = false;
        session.diagnostics.push(diagnostic(
            "AFFECTED_UNITS_ROOT_LIMIT",
            format!("{message}-state unit roots exceed affectedMaxRoots ({max_roots})"),
            None,
        ));
    }
    let scan_complete = session.complete && !root_limit;
    Ok(Side {
        session,
        roots,
        total_roots,
        root_limit,
        scan_complete,
        index: None,
        traversal: None,
    })
}

pub(super) fn announce(context: &Context, progress: Progress) {
    if let Some(sink) = &context.progress {
        sink(&progress);
    }
}

pub(super) fn step(
    stage: &str,
    state: Option<&'static str>,
    completed: u64,
    message: &str,
) -> Progress {
    Progress {
        stage: stage.into(),
        state,
        completed: Some(completed),
        total: Some(2),
        message: Some(message.to_string()),
        ..Default::default()
    }
}

/// Index the references to the changed assets and walk them back to the unit roots.
pub(super) fn reverse(
    request: &JsonObject,
    side: &mut Side,
    number: usize,
    assets: &[String],
    keys: &[String],
    units: &mut Units,
) -> Result<()> {
    if assets.is_empty() {
        return Ok(());
    }
    let index = incoming::create(
        &side.session,
        assets,
        count(request, "affectedMaxScanSources"),
        count(request, "affectedMaxIndexEdges"),
    )?;
    let traversal = index.find_many(
        &side.session,
        assets,
        &side.roots,
        &Limits {
            max_depth: count(request, "affectedMaxDepth"),
            max_nodes: count(request, "affectedMaxNodes"),
            max_edges: count(request, "affectedMaxEdges"),
            max_work_nodes: None,
            max_work_edges: None,
        },
    )?;
    for (path, key) in assets.iter().zip(keys) {
        for found in traversal.matches.get(key).map_or(&[][..], Vec::as_slice) {
            let root = &side.roots[found.root];
            add(
                units,
                &root.unit_key,
                &root.land_unit_key,
                number,
                object!(
                    "path" => path,
                    "rootPath" => &root.path,
                    "rootKind" => root.root_kind,
                    "reason" => &root.reason,
                    "chain" => found.chain.clone(),
                ),
            );
        }
    }
    side.index = Some(index);
    side.traversal = Some(traversal);
    Ok(())
}
