//! Where the table tools read from: the open pack, the other open packs, the enabled mods and vanilla, each with the
//! viewer's staged (unsaved) edits in place of what is on disk.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;
use whmm_core::pack::PackGame;

use crate::backend::Shared;
use crate::db_clone::routing::{same_path, vanilla_pack_paths, RoutingIndex};
use crate::pack_view::{resolved_key_value, Resolved, TableData, ViewSchema, ViewVersion};
use crate::packs::{read_db_table, StagedTable};
use crate::vanilla_pack_cache::VanillaPackIndexArg;

/// Why a pack takes part. The order is the order the packs are read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PackOrigin {
    /// The pack whose table is open.
    Current,
    /// Another pack open in the viewer.
    Open,
    EnabledMod,
    Vanilla,
}

pub(crate) const ALL_ORIGINS: &[PackOrigin] =
    &[PackOrigin::Current, PackOrigin::Open, PackOrigin::EnabledMod, PackOrigin::Vanilla];

#[derive(Debug, Clone)]
pub(crate) struct ToolPack {
    pub path: String,
    pub label: String,
    pub origin: PackOrigin,
}

/// What the app layer resolved for one request.
pub(crate) struct ToolEnv {
    pub shared: Arc<Shared>,
    pub game: PackGame,
    pub schema: Arc<ViewSchema>,
    pub data_folder: Option<String>,
    pub db_pack_name: String,
    pub vanilla_index: Option<VanillaPackIndexArg>,
    /// The current, open and enabled packs, each path once. Vanilla packs are not listed: they depend on the table.
    pub packs: Vec<ToolPack>,
    /// The vanilla localisation cache, when the tool asked for it and it could be built.
    pub loc_cache_path: Option<String>,
}

/// One physical table file.
#[derive(Clone)]
pub(crate) struct ToolTable {
    pub pack: Arc<ToolPack>,
    /// `db\<table>\<file>`.
    pub file_name: String,
    pub data: Arc<TableData>,
}

impl ToolTable {
    /// The schema version the rows were parsed with. Columns differ between versions: look them up by name.
    pub(crate) fn version<'s>(&self, schema: &'s ViewSchema, table: &str) -> Option<&'s ViewVersion> {
        schema.tables.get(table)?.get(self.data.parse_version?)
    }

    pub(crate) fn row_count(&self) -> usize {
        self.data.table.as_ref().map_or(0, |table| table.rows.len())
    }

    /// The cell as the renderer's `resolvedKeyValue`, in UTF-16.
    pub(crate) fn cell(&self, row: usize, column: usize) -> Option<Vec<u16>> {
        let cell = self.data.table.as_ref()?.rows.get(row)?.get(column)?;
        Some(match resolved_key_value(&cell.value, Some((&self.data.buf, cell.range.start))) {
            Resolved::Text(text) => text.encode_utf16().collect(),
            Resolved::Units(units) => units.to_vec(),
        })
    }

    pub(crate) fn cell_text(&self, row: usize, column: usize) -> Option<String> {
        self.cell(row, column).map(|units| String::from_utf16_lossy(&units))
    }
}

/// The tables of one request. The vanilla index is resolved once, and parsed staged files are kept for the request.
pub(crate) struct Sources<'a> {
    pub env: &'a ToolEnv,
    index: RoutingIndex<'a>,
    staged: RefCell<HashMap<u32, Arc<TableData>>>,
}

impl<'a> Sources<'a> {
    pub(crate) fn new(env: &'a ToolEnv) -> Self {
        Self { env, index: RoutingIndex::new(&env.shared, env.vanilla_index.as_ref()), staged: RefCell::default() }
    }

    pub(crate) fn schema(&self) -> &'a ViewSchema {
        &self.env.schema
    }

    /// The packs of `origins` that may hold `table`, each path once: a pack counts for its first origin only.
    pub(crate) fn packs_for(&self, table: &str, origins: &[PackOrigin]) -> Vec<ToolPack> {
        let mut packs: Vec<ToolPack> =
            self.env.packs.iter().filter(|pack| origins.contains(&pack.origin)).cloned().collect();
        if origins.contains(&PackOrigin::Vanilla) {
            let vanilla = vanilla_pack_paths(&self.index, self.env.data_folder.as_deref(), &self.env.db_pack_name, table);
            for path in vanilla {
                if packs.iter().any(|pack| same_path(&pack.path, &path)) {
                    continue;
                }
                let label = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
                packs.push(ToolPack { path, label, origin: PackOrigin::Vanilla });
            }
        }
        packs
    }

    /// Every file of `table` (`units_tables`) in those packs, in pack order and then name order. A pack that cannot be
    /// read is skipped. A partly read table is returned with the rows that parsed (`data.error` is set).
    pub(crate) fn tables(&self, table: &str, origins: &[PackOrigin]) -> Vec<ToolTable> {
        self.packs_for(table, origins).into_iter().flat_map(|pack| self.pack_tables(pack, table)).collect()
    }

    /// Names of the tables (`units_tables`) the pack has a file of, staged edits included, sorted.
    pub(crate) fn table_names(&self, pack_path: &str) -> Vec<String> {
        let staged = self.env.shared.packs.staged_tables(pack_path);
        let mut names: HashSet<String> = staged.upserts.iter().map(|file| file.table.clone()).collect();
        if let Ok(pack) = self.env.shared.packs.open(pack_path, self.env.game) {
            for entry in pack.entries() {
                if let Some(("db", name, _)) = crate::packs::parse_db_table_path(&entry.name) {
                    if !staged.replaces(&entry.name) {
                        names.insert(name.to_owned());
                    }
                }
            }
        }
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort();
        names
    }

    fn pack_tables(&self, pack: ToolPack, table: &str) -> Vec<ToolTable> {
        let schema = self.env.schema.as_ref();
        let pack = Arc::new(pack);
        let staged = self.env.shared.packs.staged_tables(&pack.path);
        let mut found = Vec::new();
        // A new pack has no file on disk yet: its staged tables are all there is.
        if let Ok(open) = self.env.shared.packs.open(&pack.path, self.env.game) {
            for &index in open.db_entries(table) {
                let name = &open.entries()[index].name;
                if staged.replaces(name) {
                    continue;
                }
                let data = open.table((index, schema.revision), || read_db_table(&open, index, table, schema));
                found.push(ToolTable { pack: pack.clone(), file_name: name.clone(), data });
            }
        }
        for file in staged.upserts.iter().filter(|file| file.table == table) {
            found.push(ToolTable { pack: pack.clone(), file_name: file.name.clone(), data: self.staged_data(file) });
        }
        found.sort_by(|a, b| whmm_core::pack_write::compare_packed_file_names(&a.file_name, &b.file_name));
        found
    }

    fn staged_data(&self, file: &StagedTable) -> Arc<TableData> {
        self.staged.borrow_mut().entry(file.revision).or_insert_with(|| Arc::new(file.read(&self.env.schema))).clone()
    }
}
