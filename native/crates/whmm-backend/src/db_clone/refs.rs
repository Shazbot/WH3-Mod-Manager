//! The ordered schema reference graph of DB Clone, ported from `src/schema.ts`.
//!
//! `processReferencesForGame`, `processDBFieldsThatReferenceForGame` and `processDBFieldsReferencedByForGame` build
//! three JS objects whose key order decides the order of DB Clone's output, so the graph keeps it: every map is an
//! [`OrderedMap`] and the three are built the way the TypeScript loops build them.
//!
//! - `references`: referenced table -> referenced field names, no duplicates. Tables in JSON key order, versions
//!   newest first, then fields in order.
//! - `that_reference`: table -> referencing field -> `(referenced table, referenced field)`. Versions oldest first
//!   (`versions.toReversed()`); the last value wins but a field keeps the position of its first insertion, like a JS
//!   object property.
//! - `referenced_by`: referenced table -> referenced field -> `(table, field)` pairs without duplicates, derived by
//!   walking `that_reference` in its order.
//!
//! All three add `_tables` to the referenced table (the TypeScript loader rewrites `is_reference[0]` that way; the
//! Rust `DbField.is_reference` is unsuffixed) and skip a reference whose suffixed table is not in the schema. A field
//! whose `is_reference` is null, empty or has a single entry is not a reference: in TypeScript an empty array looks up
//! the table `undefined`, which does not exist. (A single entry would add the field name `undefined` there; no bundled
//! schema has one.)
//!
//! Integer-like keys: JS enumerates array-index keys first, ascending, before the others in insertion order. The maps
//! apply that rule ([`OrderedMap::into_js_order`]); no bundled schema has such a table or field name.
use std::collections::HashMap;

use whmm_core::pack::PackGame;

use crate::pack_view::ViewSchema;

/// A string-keyed map that remembers insertion order, with JS object semantics for a repeated key (the first position
/// is kept, the last value wins).
#[derive(Debug)]
pub(crate) struct OrderedMap<V> {
    entries: Vec<(String, V)>,
    index: HashMap<String, usize>,
}

impl<V> Default for OrderedMap<V> {
    fn default() -> Self {
        Self { entries: Vec::new(), index: HashMap::new() }
    }
}

impl<V> OrderedMap<V> {
    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        self.index.get(key).map(|&i| &self.entries[i].1)
    }

    /// `(key, value)` in order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().map(|(key, value)| (key.as_str(), value))
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    fn insert(&mut self, key: &str, value: V) {
        match self.index.get(key) {
            Some(&i) => self.entries[i].1 = value,
            None => {
                self.index.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), value));
            }
        }
    }

    fn get_or_insert_with(&mut self, key: &str, make: impl FnOnce() -> V) -> &mut V {
        let i = match self.index.get(key) {
            Some(&i) => i,
            None => {
                self.index.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), make()));
                self.entries.len() - 1
            }
        };
        &mut self.entries[i].1
    }

    /// JS property enumeration order: array-index keys ascending, then the rest in insertion order.
    fn into_js_order(mut self) -> Self {
        if !self.entries.iter().any(|(key, _)| is_array_index(key)) {
            return self;
        }
        let (mut numeric, rest): (Vec<_>, Vec<_>) = self.entries.drain(..).partition(|(key, _)| is_array_index(key));
        numeric.sort_by_key(|(key, _)| key.parse::<u64>().unwrap_or(u64::MAX));
        self.entries = numeric.into_iter().chain(rest).collect();
        self.index = self.entries.iter().enumerate().map(|(i, (key, _))| (key.clone(), i)).collect();
        self
    }
}

/// A canonical array index: a decimal integer without leading zeros below 2^32 - 1.
fn is_array_index(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 10
        && bytes.iter().all(u8::is_ascii_digit)
        && (bytes.len() == 1 || bytes[0] != b'0')
        && key.parse::<u64>().is_ok_and(|n| n < 4_294_967_295)
}

/// The three maps of one schema.
#[derive(Debug)]
pub(crate) struct SchemaRefs {
    references: OrderedMap<Vec<String>>,
    that_reference: OrderedMap<OrderedMap<(String, String)>>,
    referenced_by: OrderedMap<OrderedMap<Vec<(String, String)>>>,
}

/// `(suffixed referenced table, referenced field)` of a field, if it is a reference.
fn reference_of(field: &whmm_core::db::DbField) -> Option<(String, &str)> {
    let reference = field.is_reference.as_ref()?;
    (reference.len() >= 2).then(|| (format!("{}_tables", reference[0]), reference[1].as_str()))
}

impl SchemaRefs {
    pub(crate) fn build(schema: &ViewSchema) -> Self {
        // `Object.entries(tableVersions)`: JSON key order, array-index names first.
        let mut table_order = OrderedMap::default();
        for name in &schema.table_names {
            table_order.insert(name, ());
        }
        let table_order = table_order.into_js_order();

        let mut references = OrderedMap::<Vec<String>>::default();
        for (table, _) in table_order.iter() {
            let Some(versions) = schema.tables.get(table) else { continue };
            for version in versions {
                for field in &version.db.fields {
                    let Some((referenced_table, referenced_field)) = reference_of(field) else { continue };
                    if !schema.tables.contains_key(&referenced_table) {
                        continue;
                    }
                    let fields = references.get_or_insert_with(&referenced_table, Vec::new);
                    if !fields.iter().any(|existing| existing == referenced_field) {
                        fields.push(referenced_field.to_string());
                    }
                }
            }
        }

        let mut that_reference = OrderedMap::<OrderedMap<(String, String)>>::default();
        for (table, _) in table_order.iter() {
            let Some(versions) = schema.tables.get(table) else { continue };
            for version in versions.iter().rev() {
                for field in &version.db.fields {
                    let Some((referenced_table, referenced_field)) = reference_of(field) else { continue };
                    if !schema.tables.contains_key(&referenced_table) {
                        continue;
                    }
                    that_reference
                        .get_or_insert_with(table, OrderedMap::default)
                        .insert(&field.name, (referenced_table, referenced_field.to_string()));
                }
            }
        }
        let that_reference = OrderedMap {
            entries: that_reference.entries.into_iter().map(|(table, fields)| (table, fields.into_js_order())).collect(),
            index: that_reference.index,
        }
        .into_js_order();

        let mut referenced_by = OrderedMap::<OrderedMap<Vec<(String, String)>>>::default();
        for (table, fields) in that_reference.iter() {
            for (field, (referenced_table, referenced_field)) in fields.iter() {
                let pairs = referenced_by
                    .get_or_insert_with(referenced_table, OrderedMap::default)
                    .get_or_insert_with(referenced_field, Vec::new);
                if !pairs.iter().any(|(t, f)| t == table && f == field) {
                    pairs.push((table.to_string(), field.to_string()));
                }
            }
        }
        let referenced_by = OrderedMap {
            entries: referenced_by.entries.into_iter().map(|(table, fields)| (table, fields.into_js_order())).collect(),
            index: referenced_by.index,
        }
        .into_js_order();

        Self { references: references.into_js_order(), that_reference, referenced_by }
    }

    /// `gameToReferences`: referenced table -> the fields other tables reference.
    pub(crate) fn references(&self) -> &OrderedMap<Vec<String>> {
        &self.references
    }

    /// `gameToDBFieldsThatReference`: table -> field -> `(referenced table, referenced field)`.
    pub(crate) fn that_reference(&self) -> &OrderedMap<OrderedMap<(String, String)>> {
        &self.that_reference
    }

    /// `gameToDBFieldsReferencedBy`: referenced table -> referenced field -> the `(table, field)` pairs pointing at it.
    pub(crate) fn referenced_by(&self) -> &OrderedMap<OrderedMap<Vec<(String, String)>>> {
        &self.referenced_by
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Table rules

/// `tablesToIgnore` of `src/schema.ts`.
const TABLES_TO_IGNORE: [&str; 3] = [
    "main_unit_ownership_content_pack_junctions_tables",
    "allied_recruitment_core_units_tables",
    "agent_subtype_ownership_content_pack_junctions_tables",
];

/// `DB_CLONE_UNWRITABLE_TABLE_PREFIX` of `src/utility/dbCloneTableRouting.ts`.
const UNWRITABLE_TABLE_PREFIX: &str = "start_pos_";

/// Whether DB Clone skips the table: `tablesToIgnore`, and `start_pos_*` tables, which `isDBCloneTableIgnored`
/// accepts as a table name or as a `db\<table>\...` path.
pub(crate) fn is_ignored_table(table_name_or_path: &str) -> bool {
    let table = match table_name_or_path.strip_prefix("db\\") {
        Some(rest) => rest.split('\\').next().unwrap_or(""),
        None => table_name_or_path,
    };
    TABLES_TO_IGNORE.contains(&table) || table.starts_with(UNWRITABLE_TABLE_PREFIX)
}

/// The numeric-ID column of a table. The TypeScript maps hold entries for WH3 only.
pub(crate) fn numeric_id_column(game: PackGame, table: &str) -> Option<&'static str> {
    if game != PackGame::Wh3 {
        return None;
    }
    whmm_compat::checks::numeric_id_field(table)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{json, Value};

    use super::*;
    use crate::pack_view::ViewSchema;
    use crate::packs::view_schema;

    fn field(name: &str, reference: Value) -> Value {
        json!({"name": name, "field_type": "StringU8", "is_key": false, "default_value": "", "is_filename": false,
               "is_reference": reference, "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {}})
    }

    fn reference(table: &str, field: &str) -> Value {
        json!([table, field])
    }

    /// `definitions` as raw JSON text, so a test can repeat a key (a `Value` object cannot).
    fn schema_from_text(definitions: &str) -> ViewSchema {
        ViewSchema::from_json(format!(r#"{{"definitions":{{{definitions}}}}}"#).as_bytes()).unwrap()
    }

    fn table(name: &str, versions: &[Value]) -> String {
        format!("{}:{}", Value::from(name), Value::from(versions.to_vec()))
    }

    fn version(version: i32, fields: Vec<Value>) -> Value {
        json!({"version": version, "fields": fields})
    }

    fn schema(tables: &[(&str, Vec<Value>)]) -> ViewSchema {
        schema_from_text(&tables.iter().map(|(name, versions)| table(name, versions)).collect::<Vec<_>>().join(","))
    }

    fn leaf_node(table: &str) -> (&str, Vec<Value>) {
        (table, vec![version(0, vec![field("key", Value::Null)])])
    }

    fn pairs<'a>(map: &'a OrderedMap<(String, String)>) -> Vec<(&'a str, &'a str, &'a str)> {
        map.iter().map(|(field, (table, referenced))| (field, table.as_str(), referenced.as_str())).collect()
    }

    #[test]
    fn repeated_table_key_keeps_first_position_and_last_value() {
        let one = table("a_tables", &[version(0, vec![field("first", Value::Null)])]);
        let two = table("b_tables", &[version(0, vec![])]);
        let three = table("a_tables", &[version(0, vec![field("last", Value::Null)])]);
        let schema = schema_from_text(&format!("{one},{two},{three}"));
        assert_eq!(schema.table_names, ["a_tables", "b_tables"]);
        assert_eq!(schema.tables["a_tables"][0].db.fields[0].name, "last");
    }

    #[test]
    fn versions_sort_newest_first_and_oldest_first_for_that_reference() {
        let schema = schema(&[
            leaf_node("a_tables"),
            leaf_node("b_tables"),
            (
                "t_tables",
                vec![
                    version(0, vec![field("x", reference("a", "k0")), field("y", reference("a", "k0")), field("old", reference("b", "key"))]),
                    version(1, vec![field("y", reference("b", "key")), field("x", reference("a", "k1"))]),
                ],
            ),
        ]);
        // Versions are newest first once parsed.
        assert_eq!(schema.tables["t_tables"][0].db.version, 1);
        let refs = schema.refs();
        // Oldest first: x, y, old are inserted in that order; the newest version's value wins and keeps the position.
        let fields = refs.that_reference().get("t_tables").unwrap();
        assert_eq!(pairs(fields), [("x", "a_tables", "k1"), ("y", "b_tables", "key"), ("old", "b_tables", "key")]);
        // References walk the newest version first: b.key (y), then a.k1 (x), then a.k0 (from the older version).
        assert_eq!(refs.references().get("a_tables").unwrap(), &["k1", "k0"]);
        assert_eq!(refs.references().get("b_tables").unwrap(), &["key"]);
        assert_eq!(refs.references().iter().map(|(table, _)| table).collect::<Vec<_>>(), ["b_tables", "a_tables"]);
    }

    #[test]
    fn missing_referenced_table_is_skipped_and_duplicates_are_merged() {
        let schema = schema(&[
            leaf_node("a_tables"),
            (
                "t_tables",
                vec![version(
                    0,
                    vec![
                        field("one", reference("a", "key")),
                        field("two", reference("a", "key")),
                        field("gone", reference("missing", "key")),
                        field("none", Value::Null),
                        field("empty", json!([])),
                        field("single", json!(["a"])),
                    ],
                )],
            ),
            ("u_tables", vec![version(0, vec![field("one", reference("a", "key"))])]),
        ]);
        let refs = schema.refs();
        assert_eq!(refs.references().len(), 1);
        assert_eq!(refs.references().get("a_tables").unwrap(), &["key"]);
        assert_eq!(
            refs.that_reference().iter().map(|(table, fields)| (table, fields.len())).collect::<Vec<_>>(),
            [("t_tables", 2), ("u_tables", 1)]
        );
        let by = refs.referenced_by().get("a_tables").unwrap().get("key").unwrap();
        assert_eq!(
            by,
            &[("t_tables".to_string(), "one".to_string()), ("t_tables".to_string(), "two".to_string()), ("u_tables".to_string(), "one".to_string())]
        );
    }

    #[test]
    fn referenced_by_follows_that_reference_order() {
        let schema = schema(&[
            ("z_tables", vec![version(0, vec![field("k", Value::Null), field("j", Value::Null)])]),
            ("b_tables", vec![version(0, vec![field("r", reference("z", "j")), field("s", reference("z", "k"))])]),
            ("a_tables", vec![version(0, vec![field("r", reference("z", "k"))])]),
        ]);
        let by = schema.refs().referenced_by().get("z_tables").unwrap();
        // b_tables comes first in JSON order, so z.j (b.r) is inserted before z.k.
        assert_eq!(by.iter().map(|(field, _)| field).collect::<Vec<_>>(), ["j", "k"]);
        assert_eq!(by.get("k").unwrap().iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(), ["b_tables", "a_tables"]);
    }

    #[test]
    fn integer_like_keys_enumerate_first_in_ascending_order() {
        let mut map = OrderedMap::<u8>::default();
        for key in ["b", "10", "a", "2", "01", "4294967295", "4294967294"] {
            map.insert(key, 0);
        }
        let ordered = map.into_js_order();
        assert_eq!(ordered.iter().map(|(key, _)| key).collect::<Vec<_>>(), ["2", "10", "4294967294", "b", "a", "01", "4294967295"]);
        assert!(ordered.get("a").is_some());
        let schema = schema(&[
            leaf_node("10_tables"),
            leaf_node("2_tables"),
            leaf_node("b_tables"),
            ("t_tables", vec![version(0, vec![field("f", reference("b", "key"))])]),
        ]);
        assert_eq!(schema.table_names, ["10_tables", "2_tables", "b_tables", "t_tables"]);
    }

    #[test]
    fn localised_accessors_parse_lazily_from_the_raw_version() {
        let with = json!({"version": 0, "fields": [], "localised_fields": [{"name": "title"}, {"name": "text"}], "localised_key_order": [1, 0]});
        let nulls = json!({"version": 0, "fields": [], "localised_fields": null, "localised_key_order": null});
        let without = version(0, vec![]);
        let schema = schema(&[("a_tables", vec![with]), ("b_tables", vec![nulls]), ("c_tables", vec![without])]);
        let a = &schema.tables["a_tables"][0];
        assert_eq!(a.localised_field_names().unwrap(), ["title", "text"]);
        assert_eq!(a.localised_key_order().unwrap(), [1, 0]);
        for name in ["b_tables", "c_tables"] {
            assert!(schema.tables[name][0].localised_field_names().unwrap().is_empty());
            assert!(schema.tables[name][0].localised_key_order().unwrap().is_empty());
        }
    }

    #[test]
    fn unparsable_localisation_data_is_an_error() {
        let bad_fields = json!({"version": 0, "fields": [], "localised_fields": [{"title": 1}]});
        let bad_order = json!({"version": 0, "fields": [], "localised_key_order": [-1]});
        let schema = schema(&[("a_tables", vec![bad_fields]), ("b_tables", vec![bad_order])]);
        for name in ["a_tables", "b_tables"] {
            let version = &schema.tables[name][0];
            let error = version.localised_field_names().unwrap_err();
            assert_eq!(error.code, crate::error::INVALID_ARGS);
            assert!(error.message.starts_with("Invalid localisation data in the schema: "), "{}", error.message);
            assert!(version.localised_key_order().is_err());
        }
    }

    #[test]
    fn graph_is_built_once_and_on_demand() {
        let schema = schema(&[leaf_node("a_tables")]);
        assert!(std::ptr::eq(schema.refs(), schema.refs()));
    }

    #[test]
    fn ignored_tables_include_start_pos_and_the_ignore_list() {
        assert!(is_ignored_table("start_pos_regions_tables"));
        assert!(is_ignored_table("db\\start_pos_regions_tables\\data__"));
        assert!(is_ignored_table("allied_recruitment_core_units_tables"));
        assert!(is_ignored_table("db\\main_unit_ownership_content_pack_junctions_tables\\x"));
        assert!(is_ignored_table("agent_subtype_ownership_content_pack_junctions_tables"));
        assert!(!is_ignored_table("units_tables"));
        assert!(!is_ignored_table("db\\units_tables\\start_pos_x"));
        assert!(!is_ignored_table("xstart_pos_"));
    }

    #[test]
    fn numeric_id_columns_exist_for_wh3_only() {
        assert_eq!(numeric_id_column(PackGame::Wh3, "names_tables"), Some("id"));
        assert_eq!(numeric_id_column(PackGame::Wh3, "units_tables"), None);
        for game in [PackGame::Wh2, PackGame::ThreeKingdoms, PackGame::Attila, PackGame::Troy, PackGame::Pharaoh, PackGame::Dynasties, PackGame::Rome2, PackGame::Shogun2, PackGame::Thrones] {
            assert_eq!(numeric_id_column(game, "names_tables"), None);
        }
    }

    // --- shared golden with test/dbCloneSchemaRefs.node.test.ts ---------------------------------------------------
    // Canonical text of one map: one line per leaf, in enumeration order (outer keys, inner keys, list items), fields
    // separated by a tab, each line ended by a newline, as UTF-8:
    //   references    <referencedTable> TAB <referencedField>
    //   thatReference <table> TAB <field> TAB <referencedTable> TAB <referencedField>
    //   referencedBy  <referencedTable> TAB <referencedField> TAB <table> TAB <field>
    // Digest: FNV-1a 64 (offset 0xcbf29ce484222325, prime 0x100000001b3) as 16 lower-case hex digits; `outer` is the
    // number of outer keys and `entries` the number of lines. Same definition as the TypeScript test.

    fn fnv1a64_hex(text: &str) -> String {
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in text.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{hash:016x}")
    }

    fn digest(outer: usize, lines: &[Vec<&str>]) -> Value {
        let text: String = lines.iter().map(|line| format!("{}\n", line.join("\t"))).collect();
        json!({"digest": fnv1a64_hex(&text), "outer": outer, "entries": lines.len()})
    }

    fn graph_digests(refs: &SchemaRefs) -> [Value; 3] {
        let mut references = Vec::new();
        for (table, fields) in refs.references().iter() {
            for field in fields {
                references.push(vec![table, field.as_str()]);
            }
        }
        let mut that_reference = Vec::new();
        for (table, fields) in refs.that_reference().iter() {
            for (field, (referenced_table, referenced_field)) in fields.iter() {
                that_reference.push(vec![table, field, referenced_table.as_str(), referenced_field.as_str()]);
            }
        }
        let mut referenced_by = Vec::new();
        for (referenced_table, fields) in refs.referenced_by().iter() {
            for (referenced_field, list) in fields.iter() {
                for (table, field) in list {
                    referenced_by.push(vec![referenced_table, referenced_field, table.as_str(), field.as_str()]);
                }
            }
        }
        [
            digest(refs.references().len(), &references),
            digest(refs.that_reference().len(), &that_reference),
            digest(refs.referenced_by().len(), &referenced_by),
        ]
    }

    /// The digest of the localisation data of every version (`localised_fields[].name` and `localised_key_order`),
    /// one line per entry: `<table> TAB <version> TAB <position> TAB <kind> TAB <index> TAB <value>`, with kind `field`
    /// or `key`, in table order, then version order. The position is that of the TypeScript list, which also holds
    /// the versions this parser drops (`unparsed` has their `(table, position)`). `outer` is the number of versions
    /// with any localisation data. An entry that does not parse is an error and fails the test.
    fn localised_digest(schema: &ViewSchema, unparsed: &[(String, usize)]) -> Value {
        let mut order = OrderedMap::<()>::default();
        for name in &schema.table_names {
            order.insert(name, ());
        }
        let order = order.into_js_order();
        let mut lines: Vec<Vec<String>> = Vec::new();
        let mut outer = 0;
        for (table, _) in order.iter() {
            let skipped: Vec<usize> = unparsed.iter().filter(|(name, _)| name == table).map(|(_, position)| *position).collect();
            let mut position = 0;
            for version in &schema.tables[table] {
                while skipped.contains(&position) {
                    position += 1;
                }
                let fields = version.localised_field_names().unwrap_or_else(|error| panic!("{table}: {error}"));
                let keys = version.localised_key_order().unwrap_or_else(|error| panic!("{table}: {error}"));
                if !fields.is_empty() || !keys.is_empty() {
                    outer += 1;
                }
                let at = [table.to_string(), version.db.version.to_string(), position.to_string()];
                for (index, name) in fields.iter().enumerate() {
                    lines.push([&at[..], &["field".to_string(), index.to_string(), name.clone()]].concat());
                }
                for (index, key) in keys.iter().enumerate() {
                    lines.push([&at[..], &["key".to_string(), index.to_string(), key.to_string()]].concat());
                }
                position += 1;
            }
        }
        let lines: Vec<Vec<&str>> = lines.iter().map(|line| line.iter().map(String::as_str).collect()).collect();
        digest(outer, &lines)
    }

    /// Versions that `ViewSchema::from_json` drops because a field's `field_type` is a JSON object (`SequenceU32`) and
    /// not a string: `(game, versions, fields)`. TypeScript keeps them; none has a reference field, so the graph is
    /// unaffected. Any other difference in the counts fails the test.
    const DROPPED_VERSIONS: [(&str, usize, usize); 2] = [("attila", 2, 10), ("thrones", 2, 10)];

    #[test]
    fn bundled_schema_graph_matches_typescript_golden() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let golden_text = std::fs::read_to_string(root.join("test/fixtures/dbCloneSchemaRefsGolden.json"))
            .expect("the TypeScript golden test/fixtures/dbCloneSchemaRefsGolden.json must exist");
        let golden: Value = serde_json::from_str(&golden_text).unwrap();
        let games = golden["games"].as_object().unwrap();
        assert_eq!(games.len(), 10, "one golden entry per supported game");
        let mut compared = 0;
        for (game, expected) in games {
            let file = root.join("schema").join(expected["schemaFile"].as_str().unwrap());
            if !expected["schemaFileExists"].as_bool().unwrap() {
                // TypeScript loads an empty schema for a game whose file name matches no bundled file (rome2).
                assert!(!file.exists(), "{game}: {} now exists, regenerate the golden with WHMM_UPDATE_GOLDEN=1", file.display());
                assert_eq!(expected["tables"], 0);
                continue;
            }
            assert!(file.exists(), "{game}: bundled schema {} is missing", file.display());
            let schema = view_schema(&file.to_string_lossy()).unwrap();
            let versions: usize = schema.tables.values().map(Vec::len).sum();
            let fields: usize = schema.tables.values().flatten().map(|version| version.db.fields.len()).sum();
            assert_eq!(schema.table_names.len(), expected["tables"].as_u64().unwrap() as usize, "{game}: tables");
            let (dropped_versions, dropped_fields) = DROPPED_VERSIONS
                .iter()
                .find(|(name, _, _)| name == game)
                .map_or((0, 0), |(_, versions, fields)| (*versions, *fields));
            assert_eq!(versions + dropped_versions, expected["versions"].as_u64().unwrap() as usize, "{game}: versions");
            assert_eq!(fields + dropped_fields, expected["fields"].as_u64().unwrap() as usize, "{game}: fields");
            // The dropped versions must carry no localisation data, or the clone would lose loc keys with them.
            let unparsed: Vec<(String, usize)> = expected["unparsedVersions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|version| {
                    assert_eq!(version["fields"], 0, "{game}: a dropped version has localised fields: {version}");
                    assert_eq!(version["keys"], 0, "{game}: a dropped version has a localisation key order: {version}");
                    (version["table"].as_str().unwrap().to_string(), version["position"].as_u64().unwrap() as usize)
                })
                .collect();
            assert_eq!(unparsed.len(), dropped_versions, "{game}: dropped versions");
            assert_eq!(localised_digest(&schema, &unparsed), expected["localised"], "{game}: localised");
            let [references, that_reference, referenced_by] = graph_digests(schema.refs());
            assert_eq!(references, expected["references"], "{game}: references");
            assert_eq!(that_reference, expected["thatReference"], "{game}: thatReference");
            assert_eq!(referenced_by, expected["referencedBy"], "{game}: referencedBy");
            compared += 1;
        }
        assert_eq!(compared, 9);
    }
}
