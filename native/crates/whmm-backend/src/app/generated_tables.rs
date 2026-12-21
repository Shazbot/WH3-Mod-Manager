//! What the Skills and Technology saves share: the TypeScript semantics of their payloads (`||`, `??`, `toString()`,
//! `trim()`, `replaceAll`), the schema version a save writes, the DB and loc file bytes of generated rows, and the
//! generated pack write. The TypeScript these port was `saveSkills*` / `saveTechnology*` in `ipcMainListeners.ts`.
use std::collections::HashMap;

use serde::Serialize;
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::PackGame;
use whmm_flows::js_coerce::{js_trim, replace_literal_with_pattern};
use whmm_flows::type_to_buffer::type_to_buffer;

use super::folders::node_join;
use super::games;
use crate::backend::CommandContext;
use crate::schema_cache::{default_table_versions_inner, DefaultTableVersionsArgs};

/// What a save answers (`{success, error?, packPath?, packName?, warning?}` for the renderer).
#[derive(Debug, Clone, Default, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SaveResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub pack_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub pack_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub warning: Option<String>,
    /// Skills only: the backend no longer had the model of the signature, so the save read nothing from it and the
    /// shell drops its handle.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub model_gone: bool,
}

impl SaveResult {
    pub(crate) fn failed(error: impl Into<String>) -> Self {
        Self { error: Some(error.into()), ..Self::default() }
    }

    pub(crate) fn written(pack_path: String, pack_name: String) -> Self {
        Self { success: true, pack_path: Some(pack_path), pack_name: Some(pack_name), ..Self::default() }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// JavaScript value semantics. `None` is `undefined`.

pub(crate) type Value<'a> = Option<&'a Json>;

pub(crate) fn truthy(value: Value) -> bool {
    value.is_some_and(Json::is_truthy)
}

/// `value || fallback`.
pub(crate) fn or(value: Value, fallback: &str) -> Json {
    match value {
        Some(value) if value.is_truthy() => value.clone(),
        _ => Json::from(fallback),
    }
}

/// `value ?? fallback`.
pub(crate) fn nullish(value: Value, fallback: Json) -> Json {
    match value {
        None | Some(Json::Null) => fallback,
        Some(value) => value.clone(),
    }
}

/// `String(value)` (template literals and property keys).
pub(crate) fn text(value: Value) -> String {
    value.map_or_else(|| "undefined".to_owned(), Json::to_js_string)
}

fn kind(value: Value) -> &'static str {
    match value {
        None => "undefined",
        Some(Json::Null) => "null",
        _ => "a value",
    }
}

fn cannot_read(value: Value, member: &str) -> String {
    format!("Cannot read properties of {} (reading '{member}')", kind(value))
}

/// `value.toString()`.
pub(crate) fn to_string(value: Value) -> Result<String, String> {
    match value {
        None | Some(Json::Null) => Err(cannot_read(value, "toString")),
        Some(value) => Ok(value.to_js_string()),
    }
}

/// `value.trim()` of a string.
pub(crate) fn trimmed(value: Value<'_>) -> Result<&str, String> {
    match value {
        Some(Json::Str(text)) => Ok(js_trim(text)),
        None | Some(Json::Null) => Err(cannot_read(value, "trim")),
        Some(_) => Err("trim is not a function".into()),
    }
}

/// `value?.trim()`.
pub(crate) fn opt_trimmed(value: Value<'_>) -> Result<Option<&str>, String> {
    match value {
        None | Some(Json::Null) => Ok(None),
        _ => trimmed(value).map(Some),
    }
}

/// `value?.trim() || fallback`.
pub(crate) fn trimmed_or<'a>(value: Value<'a>, fallback: &'a str) -> Result<&'a str, String> {
    Ok(opt_trimmed(value)?.filter(|text| !text.is_empty()).unwrap_or(fallback))
}

/// An array that is read without a guard (`for (const x of value)`, `value.length`).
pub(crate) fn array<'a>(value: Value<'a>, what: &str) -> Result<&'a [Json], String> {
    match value {
        Some(Json::Arr(items)) => Ok(items),
        None | Some(Json::Null) => Err(cannot_read(value, what)),
        Some(_) => Err(format!("{what} is not a list")),
    }
}

/// `value || []`.
pub(crate) fn array_or_empty<'a>(value: Value<'a>, what: &str) -> Result<&'a [Json], String> {
    if truthy(value) {
        array(value, what)
    } else {
        Ok(&[])
    }
}

/// The identity of a value as a `Set` / `Map` key (`1` and `"1"` differ; `undefined` and `null` differ).
pub(crate) fn id(value: Value) -> String {
    value.map_or_else(String::new, Json::to_json_string)
}

/// `replaceAll` of each placeholder in turn (the replacement's `$` patterns expand, as in JavaScript).
pub(crate) fn fill_template(template: &str, variables: &[(&str, &str)]) -> String {
    variables.iter().fold(template.to_owned(), |out, (placeholder, value)| {
        replace_literal_with_pattern(&out, placeholder, value)
    })
}

/// `nodeKey` with the first 8 bytes of the SHA-256 of `scope`, base64url.
pub(crate) fn append_scope_hash(node_key: &str, scope: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let hex = whmm_native_patches::hashing::sha256_hex(scope.as_bytes());
    let value = u64::from_str_radix(&hex[..16], 16).expect("sha256 hex");
    // 8 bytes are 11 characters, the last one holding the low 4 bits followed by two zero bits.
    let wide = u128::from(value) << 2;
    let hash: String = (0..11).map(|i| ALPHABET[((wide >> (60 - 6 * i)) & 63) as usize] as char).collect();
    if node_key.ends_with('_') {
        format!("{node_key}{hash}")
    } else {
        format!("{node_key}_{hash}")
    }
}

/// `appData.moddersPrefix.trim().replace(/_+$/, "") || "custom"`.
pub(crate) fn generation_prefix(prefix: &str) -> String {
    let prefix = js_trim(prefix).trim_end_matches('_');
    if prefix.is_empty() { "custom" } else { prefix }.to_owned()
}

// ---------------------------------------------------------------------------------------------------------------
// The app state a save reads, and the schema it writes with.

pub(crate) struct SaveContext {
    pub game: String,
    pub data_folder: String,
    pub prefix: String,
    schema_path: String,
    user_data: String,
}

/// The current game, its data folder (the save stops without one), the modders prefix and the schema file.
pub(crate) fn save_context(ctx: &CommandContext) -> Result<SaveContext, String> {
    let state = &ctx.backend().shared.app;
    let game = state.current_game();
    let (data_folder, prefix) = state.read(|inner| {
        let data_folder = inner
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|all| all.get(&game))
            .and_then(|paths| paths.get("dataFolder"))
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        (data_folder, inner.fields.get("moddersPrefix").and_then(Json::as_str).unwrap_or_default().to_owned())
    });
    if data_folder.is_empty() {
        return Err("Data folder not found".into());
    }
    let facts = state.facts().ok_or_else(|| "The app state is not initialised".to_owned())?;
    let schema_name = games::schema_file_name(&game).ok_or_else(|| format!("Unknown game {game}"))?;
    Ok(SaveContext {
        schema_path: node_join(&[&facts.schema_dir, schema_name]),
        user_data: facts.user_data_dir.clone(),
        prefix: generation_prefix(&prefix),
        game,
        data_folder,
    })
}

struct Column {
    name: String,
    field_type: String,
    default_value: Json,
}

#[derive(Clone, Copy)]
struct Version<'a> {
    version: i32,
    columns: &'a [Column],
}

/// The generated packed files of one save, written with the version each table has in the vanilla DB pack (else the
/// newest the schema knows).
pub(crate) struct GeneratedTables {
    schema: std::sync::Arc<crate::pack_view::ViewSchema>,
    default_versions: Json,
    columns: HashMap<String, (i32, Vec<Column>)>,
    pub files: Vec<(String, Vec<u8>)>,
}

/// A row as the TypeScript built it: column name to value; a column that is absent takes the schema default.
pub(crate) type Row = JsonObject;

/// `row[column] = value`, where `undefined` leaves the column to its default.
pub(crate) fn set(row: &mut Row, column: &str, value: Value) {
    match value {
        Some(value) => {
            row.insert(column, value.clone());
        }
        None => {
            row.remove(column);
        }
    }
}

pub(crate) fn row<const N: usize>(pairs: [(&str, Json); N]) -> Row {
    pairs.into_iter().map(|(key, value)| (key.to_owned(), value)).collect()
}

impl GeneratedTables {
    pub(crate) fn open(ctx: &CommandContext, save: &SaveContext) -> Result<Self, String> {
        let schema = crate::packs::view_schema(&save.schema_path).map_err(|error| error.message)?;
        let db_pack = games::db_pack_name(&save.game).map(|name| node_join(&[&save.data_folder, name]));
        let default_versions = default_table_versions_inner(DefaultTableVersionsArgs {
            game: save.game.clone(),
            db_pack_path: db_pack,
            schema_path: save.schema_path.clone(),
            user_data_path: save.user_data.clone(),
        })
        .map_err(|error| error.message)?
        .map_or(Json::Null, |record| record.versions);
        if ctx.backend().shared.app.current_game() != save.game {
            return Err("The game changed while reading default table versions.".into());
        }
        Ok(Self { schema, default_versions, columns: HashMap::new(), files: Vec::new() })
    }

    fn version(&mut self, table: &str) -> Result<Version<'_>, String> {
        if !self.columns.contains_key(table) {
            let versions = self.schema.tables.get(table).filter(|versions| !versions.is_empty());
            let versions = versions.ok_or_else(|| format!("No schema found for {table}"))?;
            let preferred = self.default_versions.get(table);
            let chosen = versions
                .iter()
                .find(|v| matches!(preferred, Some(Json::Num(n)) if *n == f64::from(v.db.version)))
                .unwrap_or(&versions[0]);
            let raw = Json::parse(&chosen.json()).map_err(|error| error.to_string())?;
            let fields = raw.get("fields").and_then(Json::as_arr);
            let columns = chosen
                .db
                .fields
                .iter()
                .enumerate()
                .map(|(index, field)| Column {
                    name: field.name.clone(),
                    field_type: field.field_type.name().to_owned(),
                    default_value: nullish(fields.and_then(|f| f.get(index)).and_then(|f| f.get("default_value")), Json::from("")),
                })
                .collect();
            self.columns.insert(table.to_owned(), (chosen.db.version, columns));
        }
        let (version, columns) = &self.columns[table];
        Ok(Version { version: *version, columns })
    }

    /// The column names of the version a save writes for `table`.
    pub(crate) fn has_column(&mut self, table: &str, column: &str) -> Result<bool, String> {
        Ok(self.version(table)?.columns.iter().any(|c| c.name == column))
    }

    /// Whether a file of `table` was added.
    pub(crate) fn has_table(&self, table: &str) -> bool {
        let prefix = format!("db\\{table}\\");
        self.files.iter().any(|(name, _)| name.starts_with(&prefix))
    }

    /// Adds `db\<table>\<file>` with the rows; no rows, no file.
    pub(crate) fn add(&mut self, table: &str, file: &str, rows: &[Row]) -> Result<(), String> {
        // As in TypeScript, the schema of a table is looked up (and may be missing) even when it gets no rows.
        self.version(table)?;
        if rows.is_empty() {
            return Ok(());
        }
        self.add_file(table, file, rows)
    }

    /// The same, but the file is written even without rows.
    pub(crate) fn add_file(&mut self, table: &str, file: &str, rows: &[Row]) -> Result<(), String> {
        let version = self.version(table)?;
        let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
        out.extend_from_slice(&version.version.to_le_bytes());
        out.push(1);
        out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
        for row in rows {
            for column in version.columns {
                let value = row.get(&column.name).unwrap_or(&column.default_value);
                out.extend(type_to_buffer(&column.field_type, value)?);
            }
        }
        self.files.push((format!("db\\{table}\\{file}"), out));
        Ok(())
    }

    /// Adds `text\db\<file>.loc` with `(key, text)` rows (the tooltip flag is false); no rows, no file.
    pub(crate) fn add_loc(&mut self, file: &str, header: LocHeader, rows: &[(String, Json)]) -> Result<(), String> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0];
        let version = match header {
            LocHeader::Version1 => 1,
            LocHeader::RowCountTwice => rows.len() as i32,
        };
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
        for (key, value) in rows {
            out.extend(type_to_buffer("StringU16", &Json::from(key.as_str()))?);
            out.extend(type_to_buffer("StringU16", value)?);
            out.push(0);
        }
        self.files.push((format!("text\\db\\{file}.loc"), out));
        Ok(())
    }
}

/// The version field of a loc file. Three of the four TypeScript saves wrote one buffer for the version and the row
/// count and changed it in between, so their files carry the row count in both places; that is kept.
#[derive(Clone, Copy)]
pub(crate) enum LocHeader {
    Version1,
    RowCountTwice,
}

/// `packName` with `.pack`, and its path in `packDirectory`, else in the data folder.
pub(crate) fn pack_target(data: &Json, data_folder: &str) -> Result<(String, String), String> {
    let name = match data.get("packName") {
        Some(Json::Str(name)) => name,
        other => return Err(cannot_read(other, "endsWith")),
    };
    let name = if name.ends_with(".pack") { name.clone() } else { format!("{name}.pack") };
    let folder = or(data.get("packDirectory"), data_folder);
    let folder = folder.as_str().ok_or("The \"path\" argument must be of type string")?;
    let path = node_join(&[folder, &name]);
    Ok((path, name))
}

/// Writes the files as a new pack (the same writer and reader invalidation as `pack_write_generated`).
pub(crate) fn write(ctx: &CommandContext, game: &str, path: &str, tables: GeneratedTables) -> Result<(), String> {
    let game = PackGame::from_id(game).ok_or_else(|| format!("Unknown game {game}"))?;
    log::info!("Writing generated pack to {path} with {} tables", tables.files.len());
    for (name, bytes) in &tables.files {
        log::info!("  {name}: {} bytes", bytes.len());
    }
    let files = tables.files.into_iter().map(|(name, bytes)| (name.encode_utf16().collect(), bytes)).collect();
    crate::packs::write_generated(ctx.backend(), path.to_owned(), game, files).map_err(|error| error.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values from Node: `createHash("sha256").update(s).digest().subarray(0, 8).toString("base64url")`.
    #[test]
    fn the_scope_hash_is_the_typescript_one() {
        assert_eq!(append_scope_hash("key", "campf1"), "key_LUiLidZKPuI");
        assert_eq!(append_scope_hash("key_", "campf1"), "key_LUiLidZKPuI");
    }

    #[test]
    fn templates_expand_replacement_patterns_in_order() {
        assert_eq!(fill_template("${a}-${b}", &[("${a}", "${b}"), ("${b}", "x")]), "x-x");
        assert_eq!(fill_template("[${a}]", &[("${a}", "$&$$")]), "[${a}$]");
        assert_eq!(generation_prefix("  my_pre__ "), "my_pre");
        assert_eq!(generation_prefix("___"), "custom");
    }
}
