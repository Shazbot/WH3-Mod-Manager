//! Pack preparation of the launch (T6a2): the part of `startGame` between the sorted mod list and the flows. A child
//! module of `launch.rs`, so it shares the orchestrator's private state.
//!
//! What it does, in the order `startGame` does it: strips the options the game does not support, builds the
//! modding-folder packs (`createModdingFolderPacks`, `replaceEnabledModsWithGeneratedPacks`), writes the option pack
//! `<userData>/tempPacks/!!!!out.pack` (LuaSocket loader, units as generals, skipped intros, script logging, auto start,
//! Mixer startpos) with the lock/retry/terminate loop of `launchOptionPack.ts`, and writes the data overwrite packs
//! `<game>/whmm_overwrites/<mod>.pack` (`prepareLaunchOverwritePacks`).
//!
//! Deviations from the TypeScript, all on purpose:
//! - The units-as-generals entry writes the real row count. `serializeOptionPackEntry` divided the number of fields by
//!   the field count of a hard-coded 10 field version, so a table of the real 11 field version claimed `floor(11N/10)`
//!   rows (right only below ten rows).
//! - The units-as-generals tables are read afresh from each pack; TypeScript reused `appData.packsData`, which also
//!   holds packs opened elsewhere in the session.
//! - A modding-folder or overwrite failure that TypeScript only `console.log`s ends the launch with the generic
//!   outcome text, as before, but the log line goes to the application log.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use whmm_core::db::{self, CellValue, DbHeader, DbVersion, FieldType, Schema};
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};
use whmm_core::pack_write::compare_packed_file_names;

use super::{Captured, Launch, LaunchEnv, LaunchPlatform, StartGameResult, STOPPED_MESSAGE};
use crate::app::games;
use crate::launch_io::ExtraModListLine;
use crate::launch_packs::{
    self, AutoStartScripts, EncodeOverwriteRowsArgs, OptionPackFlags, OverwriteCell,
    OverwritePreflightArgs, OverwritePreflightTarget, OverwritePreflightVersion, OverwriteRowRule,
    WriteOptionPackArgs,
};
use crate::modding_packs::{self, EnabledMod};

/// `WHMM_MODDING_FOLDER`.
const WHMM_MODDING_FOLDER: &str = "whmm_modding";
const OVERWRITES_FOLDER: &str = "whmm_overwrites";
const OPTION_PACK_NAME: &str = "!!!!out.pack";
const OPTION_PACK_MAX_ATTEMPTS: usize = 10;
const MIXER_CAMPAIGN: &str = "wh3_main_combi";
const MIXER_CACHE_DIR: &str = "mixer-startpos";
const MIXER_FAILED_MESSAGE: &str = "Couldn't trim Mixer startpos; launching with Mixer's original";
const LUA_SOCKET_DLL: &str = "WH3LuaSocketLate.dll";

fn text(value: &Json, key: &str) -> String {
    value.get(key).map(Json::to_js_string).unwrap_or_default()
}

fn truthy(value: &Json, key: &str) -> bool {
    value.get(key).is_some_and(Json::is_truthy)
}

/// `startGameOptions[key]` as JavaScript truthiness.
fn option(options: &Json, key: &str) -> bool {
    truthy(options, key)
}

/// `Path#join` with a trailing separator, as `nodePath.join(gamePath, "/whmm_overwrites/")` gives.
fn with_trailing_separator(path: &Path) -> String {
    let mut text = path.to_string_lossy().into_owned();
    if !text.ends_with(std::path::MAIN_SEPARATOR) {
        text.push(std::path::MAIN_SEPARATOR);
    }
    text
}

// ---------------------------------------------------------------------------------------------------------------
// Options the game does not support

/// The first lines of the TypeScript `try`: every supported option the current game lacks is switched off.
pub(super) fn strip_unsupported_options(options: &mut Json, game: &str) {
    let supported = games::supported_game_options(game);
    let Some(object) = options.as_obj_mut() else {
        return;
    };
    for (name, key) in games::SUPPORTED_GAME_OPTIONS {
        if !supported.contains(name) {
            log::info!("setting startGameOption {key} to false");
            object.insert(*key, Json::Bool(false));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Modding-folder packs

/// `createGeneratedModdingPackMod`: the `Mod` of a pack the modding folder produced.
fn generated_modding_mod(pack: &modding_packs::ModdingFolderPack, source: Option<&Json>) -> Json {
    let pack_path = pack.pack_path.to_string_lossy().into_owned();
    let (mut size, mut last_changed_local) = (
        source
            .and_then(|m| m.get("size"))
            .cloned()
            .unwrap_or(Json::Num(0.0)),
        source.and_then(|m| m.get("lastChangedLocal")).cloned(),
    );
    match std::fs::metadata(&pack.pack_path) {
        Ok(meta) => {
            size = Json::Num(meta.len() as f64);
            if let Ok(modified) = meta.modified() {
                if let Ok(since) = modified.duration_since(std::time::UNIX_EPOCH) {
                    last_changed_local = Some(Json::Num(since.as_secs_f64() * 1000.0));
                }
            }
        }
        Err(error) => log::error!("Failed to stat generated modding pack {pack_path}: {error}"),
    }
    let inherited = |key: &str| source.and_then(|m| m.get(key)).cloned();
    let text_or = |key: &str, default: &str| -> Json {
        match source.and_then(|m| m.get(key)) {
            Some(value) if value.is_truthy() => value.clone(),
            _ => Json::Str(default.to_owned()),
        }
    };
    let mut generated = JsonObject::new();
    generated.insert("humanName", text_or("humanName", ""));
    generated.insert("name", Json::Str(pack.pack_name.clone()));
    generated.insert("path", Json::Str(pack_path.clone()));
    generated.insert("imgPath", text_or("imgPath", ""));
    generated.insert("workshopId", Json::Str(String::new()));
    generated.insert("isEnabled", Json::Bool(true));
    generated.insert(
        "modDirectory",
        Json::Str(
            pack.pack_path
                .parent()
                .map(|parent| parent.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
    );
    generated.insert("isInData", Json::Bool(false));
    generated.insert("isInModding", Json::Bool(false));
    for (key, value) in [
        ("lastChanged", inherited("lastChanged")),
        ("lastChangedLocal", last_changed_local),
        ("loadOrder", inherited("loadOrder")),
    ] {
        if let Some(value) = value {
            generated.insert(key, value);
        }
    }
    generated.insert("author", text_or("author", ""));
    generated.insert("isDeleted", Json::Bool(false));
    generated.insert(
        "isMovie",
        Json::Bool(source.is_some_and(|m| truthy(m, "isMovie"))),
    );
    for key in ["hasStartpos", "dependencyPacks", "reqModIdToName"] {
        if let Some(value) = inherited(key) {
            generated.insert(key, value);
        }
    }
    generated.insert("size", size);
    generated.insert("isSymbolicLink", Json::Bool(false));
    generated.insert(
        "tags",
        match source.and_then(|m| m.get("tags")) {
            Some(tags) if tags.is_truthy() => tags.clone(),
            _ => Json::Arr(vec![Json::Str("mod".to_owned())]),
        },
    );
    Json::Obj(generated)
}

/// `replaceEnabledModsWithGeneratedPacks`.
fn replace_enabled_mods_with_generated_packs(
    launch: &Launch<'_>,
    enabled: Vec<Json>,
    generated: Vec<Json>,
) -> Vec<Json> {
    let generated_names: HashSet<String> = generated.iter().map(|m| text(m, "name")).collect();
    let mut merged: Vec<Json> = enabled
        .into_iter()
        .filter(|m| !generated_names.contains(&text(m, "name")))
        .collect();
    merged.extend(generated);
    launch.state.sort_by_name_and_load_order(merged)
}

/// `packDataOverwrites[source]` / `userFlowOptions[source]` follow the pack a modding folder replaced.
pub(super) fn rekey_option_map(options: &mut Json, map_key: &str, source: &str, generated: &str) {
    let Some(map) = options
        .as_obj_mut()
        .and_then(|object| object.get_mut(map_key))
        .and_then(Json::as_obj_mut)
    else {
        return;
    };
    let moved = map.get(source).filter(|value| value.is_truthy()).cloned();
    if let Some(value) = moved {
        if !map.get(generated).is_some_and(Json::is_truthy) {
            map.insert(generated, value);
        }
    }
    map.remove(source);
}

/// The modding-folder step (`createModdingFolderPacks` through `replaceEnabledModsWithGeneratedPacks`). `Err` ends
/// the launch; the failure is already logged.
async fn modding_folder_packs(
    launch: &mut Launch<'_>,
    captured: &Captured,
    options: &mut Json,
    sorted: Vec<Json>,
) -> Result<Vec<Json>, StartGameResult> {
    let Some(pack_game) = PackGame::from_id(&captured.game) else {
        return Ok(sorted);
    };
    let enabled: Vec<EnabledMod> = sorted
        .iter()
        .map(|m| EnabledMod {
            name: text(m, "name"),
            path: text(m, "path"),
        })
        .collect();
    let modding_path = Path::new(&captured.data_folder).join("modding");
    let output_path = Path::new(&captured.game_path).join(WHMM_MODDING_FOLDER);
    let schema_path = launch.schema_path(&captured.game);
    let (modding, output) = (modding_path.clone(), output_path.clone());
    let made = launch
        .backend
        .spawn_cpu(move || {
            let mut schema = || crate::rpfm_tsv::shared_schema(&schema_path);
            modding_packs::create_modding_folder_packs(
                &modding,
                &output,
                pack_game,
                &enabled,
                &mut schema,
            )
        })
        .await;
    let packs = match made {
        Ok(Ok(packs)) => packs,
        Ok(Err(message)) => return Err(launch.abort_quietly(&message).await),
        Err(error) => return Err(launch.abort_quietly(&error.message).await),
    };
    if packs.is_empty() {
        return Ok(sorted);
    }
    let generated: Vec<Json> = packs
        .iter()
        .map(|pack| {
            generated_modding_mod(
                pack,
                pack.source_mod_index.and_then(|index| sorted.get(index)),
            )
        })
        .collect();
    for pack in &packs {
        let Some(source) = pack.source_mod_index.and_then(|index| sorted.get(index)) else {
            continue;
        };
        let (source_path, generated_path) =
            (text(source, "path"), pack.pack_path.to_string_lossy());
        if source_path == generated_path {
            continue;
        }
        for map_key in ["packDataOverwrites", "userFlowOptions"] {
            rekey_option_map(options, map_key, &source_path, &generated_path);
        }
    }
    let count = generated.len();
    let result = replace_enabled_mods_with_generated_packs(launch, sorted, generated);
    log::info!(
        "Generated {count} pack(s) from Data/modding in {}",
        output_path.display()
    );
    Ok(result)
}

// ---------------------------------------------------------------------------------------------------------------
// Units as generals

const PERMISSIONS_PREFIX: &str = "db\\units_custom_battle_permissions_tables\\";
const PERMISSIONS_OUTPUT_GUID: &str = "129d32d8-3563-4d4f-8e19-a815e834e456";
/// The table version the output entry carries, whatever the version of the rows in it.
const PERMISSIONS_OUTPUT_VERSION: i32 = 11;

/// One `units_custom_battle_permissions_tables` file of a pack.
pub(super) struct PermissionTable {
    pub name: String,
    /// The version marker of the table, if it has one.
    pub version: Option<i32>,
    pub bytes: Vec<u8>,
}

/// The permission tables of one readable pack.
pub(super) struct PackPermissionTables {
    pub path: String,
    pub file_name: String,
    pub tables: Vec<PermissionTable>,
}

/// `readTablesFromMods` for the permissions table: an unreadable pack is skipped.
fn read_permission_tables(path: &str, game: PackGame) -> Option<PackPermissionTables> {
    let reader = match PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) {
        Ok(reader) => reader,
        Err(error) => {
            log::error!(
                "readTablesFromMods: skipping unreadable pack {path}: {}",
                error.0
            );
            return None;
        }
    };
    let mut tables = Vec::new();
    for (index, entry) in reader.index().entries.iter().enumerate() {
        if !entry.name.starts_with(PERMISSIONS_PREFIX) {
            continue;
        }
        let Ok(bytes) = reader.read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) else {
            continue;
        };
        let version = db::read_preamble(&bytes)
            .ok()
            .and_then(|preamble| preamble.version);
        tables.push(PermissionTable {
            name: entry.name.clone(),
            version,
            bytes,
        });
    }
    let file_name = Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(PackPermissionTables {
        path: path.to_owned(),
        file_name,
        tables,
    })
}

/// `resolveParsedDBVersion` over the schema versions of one table.
fn resolve_parsed_version(versions: &[DbVersion], file_version: Option<i32>) -> Option<&DbVersion> {
    let wanted = file_version;
    let chosen = versions
        .iter()
        .find(|candidate| Some(candidate.version) == wanted)
        .or_else(|| versions.iter().find(|candidate| candidate.version == 0))?;
    if file_version.is_some_and(|file| chosen.version < file) {
        return None;
    }
    Some(chosen)
}

/// `createBattlePermissionsData` + `serializeOptionPackEntry`: the table entry that makes every unit a general.
/// `packs_data` are the packs that were read (`appData.packsData`), `enabled_paths` the packs whose rows count, in load
/// order (enabled mods, then the vanilla packs); `schema` answers the version of the permissions table for a file
/// version. Rows go in load order and by table name within a pack, so every PC with the same mods writes the same
/// bytes. `None` when there is no vanilla `db.pack` table to take the version from.
pub(super) fn units_as_generals_entry(
    packs_data: &[PackPermissionTables],
    enabled_paths: &[String],
    schema: &dyn Fn(Option<i32>) -> Option<DbVersion>,
) -> Option<Vec<u8>> {
    let vanilla = packs_data
        .iter()
        .find(|pack| pack.file_name == "db.pack")?
        .tables
        .first()?;
    let vanilla_version = vanilla.version;
    let mut seen: HashSet<&str> = HashSet::new();
    let mut tables: Vec<(DbVersion, Vec<Vec<CellValue>>)> = Vec::new();
    for path in enabled_paths {
        if !seen.insert(path.as_str()) {
            continue;
        }
        let Some(pack) = packs_data.iter().find(|pack| &pack.path == path) else {
            continue;
        };
        let mut matching: Vec<&PermissionTable> = pack
            .tables
            .iter()
            .filter(|table| table.version == vanilla_version)
            .collect();
        matching.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
        for table in matching {
            let Some(version) = schema(table.version) else {
                continue;
            };
            let Ok(parsed) = db::parse_db_table_gui(&table.bytes, &version) else {
                continue;
            };
            let mut rows: Vec<Vec<CellValue>> = parsed
                .rows
                .into_iter()
                .map(|row| row.into_iter().map(|cell| cell.value).collect())
                .collect();
            if let Some(general) = version.fields.iter().position(|f| f.name == "general_unit") {
                let mut doubled: Vec<Vec<CellValue>> = Vec::new();
                for row in &mut rows {
                    match row.get_mut(general) {
                        Some(CellValue::Boolean(1)) => {
                            let mut copy = row.clone();
                            copy[general] = CellValue::Boolean(0);
                            doubled.push(copy);
                        }
                        Some(cell @ CellValue::Boolean(_)) => *cell = CellValue::Boolean(1),
                        _ => {}
                    }
                }
                rows.extend(doubled);
            }
            tables.push((version, rows));
        }
    }
    let header = DbHeader {
        preamble: None,
        guid: Some(PERMISSIONS_OUTPUT_GUID.encode_utf16().collect()),
        version: Some(PERMISSIONS_OUTPUT_VERSION),
        table_flag: 1,
    };
    let total: usize = tables.iter().map(|(_, rows)| rows.len()).sum();
    let mut out = db::encode_db_table_header(&header, total).ok()?;
    for (version, rows) in &tables {
        for row in rows {
            for (cell, field) in row.iter().zip(&version.fields) {
                db::serialize_cell(&field.field_type, cell, &mut out).ok()?;
            }
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------------------------
// LuaSocket

/// `luaSocketLoaderScript`: the loader the option pack carries; on Linux the DLL path is a Wine path.
pub(super) fn lua_socket_loader_script(dll_path: &str, platform: LaunchPlatform) -> String {
    let game_path = if platform == LaunchPlatform::Linux {
        whmm_native_patches::helper::to_wine_path(dll_path)
    } else {
        dll_path.to_owned()
    };
    let lua_string = format!(
        "\"{}\"",
        game_path.replace('\\', "\\\\").replace('"', "\\\"")
    );
    LUA_SOCKET_LOADER.replace("{DLL_PATH}", &lua_string)
}

const LUA_SOCKET_LOADER: &str = "-- WHMM normal-mod loader: delayed native load on WH3's own Lua thread.
if rawget(_G,'__wh3_socket_late_loader') then return end
local environment=getfenv(1)
local dll_path={DLL_PATH}
local timer='wh3_socket_late_attach_v1'
local state={dll_path=dll_path,phase='waiting for UI'}
_G.__wh3_socket_late_loader=state
local function attach()
    state.phase='loading'
    local entry,err=package.loadlib(dll_path,'luaopen_wh3_socket_late')
    if type(entry)~='function' then
        state.phase='failed';state.error=tostring(err)
        out('WH3 late socket loader: '..state.error)
        return
    end
    local ok,result=pcall(entry,environment)
    if not ok or type(result)~='table' then
        state.phase='failed';state.error=tostring(result or 'native host/build guard rejected initialization')
        out('WH3 late socket loader: '..state.error)
        return
    end
    state.phase='loaded';state.native=result
    out('WH3 late socket loader: loaded external DLL on Lua thread '..tostring(result.lua_thread_id))
end
local armed=false
local function arm()
    if armed then return end
    armed=true;state.phase='delayed load scheduled'
    core:add_listener(timer,'RealTimeTrigger',function(context) return context.string==timer end,attach,false)
    real_timer.register_singleshot(timer,5000)
end
core:add_ui_created_callback(arm)
if core:is_battle() or core.ui_is_created then arm() end
";

/// `ensureLuaSocketDll`: copies the DLL to `<userData>/luaSocket/<hash16>/`; the game pins loaded DLLs, so versions
/// never overwrite each other.
pub(super) fn ensure_lua_socket_dll(user_data: &Path, source: &Path) -> Result<PathBuf, String> {
    let is_file = std::fs::metadata(source).is_ok_and(|meta| meta.is_file());
    if !is_file {
        return Err(format!("LuaSocket DLL is missing: {}", source.display()));
    }
    let bytes = std::fs::read(source).map_err(|error| error.to_string())?;
    let source_hash = whmm_core::sha256::sha256_hex(&bytes);
    let directory = user_data.join("luaSocket").join(&source_hash[..16]);
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let target = directory.join(LUA_SOCKET_DLL);
    let existing = std::fs::read(&target)
        .ok()
        .map(|existing| whmm_core::sha256::sha256_hex(&existing));
    if existing.as_deref() != Some(source_hash.as_str()) {
        std::fs::copy(source, &target).map_err(|error| error.to_string())?;
    }
    Ok(target)
}

/// `luaSocketDllResourcePath`: the packaged copy beside the executable, else the repository's `tools/luaSocket`.
fn lua_socket_dll_source(env: &LaunchEnv, exe_dir: &str) -> PathBuf {
    if let Some(path) = &env.lua_socket_dll {
        return path.clone();
    }
    let packaged = [
        Path::new(exe_dir)
            .join("resources")
            .join("luaSocket")
            .join(LUA_SOCKET_DLL),
        Path::new(exe_dir).join("luaSocket").join(LUA_SOCKET_DLL),
    ];
    if let Some(found) = packaged.iter().find(|path| path.exists()) {
        return found.clone();
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tools/luaSocket")
        .join(LUA_SOCKET_DLL)
}

// ---------------------------------------------------------------------------------------------------------------
// The option pack

/// What the option pack step produced.
struct OptionPackOutcome {
    extras: Vec<ExtraModListLine>,
    /// The option pack, when it was written (`startGameTempPackPath`).
    temp_pack_path: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
enum WriteOutcome {
    Written,
    NothingToWrite,
    LockTimeout,
    Error,
}

fn is_lock_error(error: &crate::error::CommandError) -> bool {
    matches!(error.code.as_str(), "EBUSY" | "EPERM" | "EACCES" | "OS_1")
}

/// The vanilla packs as `Mod` objects (`gameToVanillaPacksData`).
fn vanilla_pack_mods(game: &str, data_folder: &str) -> Vec<Json> {
    games::vanilla_packs(game)
        .iter()
        .map(|name| {
            let mut object = JsonObject::new();
            object.insert("humanName", Json::Str(String::new()));
            object.insert("name", Json::Str((*name).to_owned()));
            object.insert(
                "path",
                Json::Str(
                    Path::new(data_folder)
                        .join(name)
                        .to_string_lossy()
                        .into_owned(),
                ),
            );
            object.insert("isEnabled", Json::Bool(true));
            object.insert("modDirectory", Json::Str(data_folder.to_owned()));
            object.insert("isInData", Json::Bool(true));
            object.insert("isInModding", Json::Bool(false));
            Json::Obj(object)
        })
        .collect()
}

/// The auto-start Lua texts of `src/helperPackData.ts`.
fn auto_start_scripts() -> AutoStartScripts {
    AutoStartScripts {
        custom_battle: include_str!("launch_prep/pj_auto_custom_battles.lua").to_owned(),
        new_campaign: include_str!("launch_prep/pj_auto_new_campaign.lua").to_owned(),
        new_campaign_continue: include_str!("launch_prep/pj_auto_new_campaign_continue.lua")
            .to_owned(),
    }
}

impl Launch<'_> {
    fn user_data(&self) -> PathBuf {
        PathBuf::from(
            self.state
                .facts()
                .map(|f| f.user_data_dir)
                .unwrap_or_default(),
        )
    }

    fn schema_path(&self, game: &str) -> String {
        let dir = self.state.facts().map(|f| f.schema_dir).unwrap_or_default();
        let name = games::schema_file_name(game).unwrap_or_default();
        Path::new(&dir).join(name).to_string_lossy().into_owned()
    }

    /// A failure TypeScript only `console.log`s: the launch ends with the generic outcome after the cleanup.
    async fn abort_quietly(&mut self, message: &str) -> StartGameResult {
        log::error!("{message}");
        self.clean_staging_after_failed_launch().await;
        StartGameResult::failed(STOPPED_MESSAGE)
    }

    fn terminate_game(&self, process_name: &'static str) {
        if let Some(hook) = &self.env.terminate_game {
            hook();
            return;
        }
        let backend = self.backend.clone();
        tokio::spawn(async move {
            let _ = backend
                .spawn_cpu(move || {
                    let platform = if cfg!(windows) { "win32" } else { "linux" };
                    if let Err(error) =
                        crate::launch_io::terminate_game_process(process_name, platform)
                    {
                        log::error!("terminate game error: {}", error.message);
                    }
                })
                .await;
        });
    }

    /// `getTrimmedMixerStartpos`: the cached trimmed startpos file, or `None` (a failure never blocks the launch).
    async fn trimmed_mixer_startpos(
        &self,
        sorted: &[Json],
        vanilla: &[Json],
        user_data: &Path,
    ) -> Option<String> {
        let mixer = sorted
            .iter()
            .find(|m| text(m, "name").to_lowercase() == "!b_mixer.pack");
        let args = crate::mixer_startpos::MixerStartposTrimArgs {
            game: "wh3".to_owned(),
            schema_path: self.schema_path("wh3"),
            mixer_path: mixer.map(|m| text(m, "path")),
            sorted_mods: sorted
                .iter()
                .map(|m| crate::mixer_startpos::MixerModArg {
                    name: text(m, "name"),
                    path: text(m, "path"),
                    has_startpos: m.get("hasStartpos").map(Json::is_truthy),
                    last_changed_local: match m.get("lastChangedLocal") {
                        Some(Json::Num(number)) => Some(*number),
                        _ => None,
                    },
                })
                .collect(),
            vanilla_pack_paths: vanilla.iter().map(|m| text(m, "path")).collect(),
            cache_dir: user_data
                .join(MIXER_CACHE_DIR)
                .to_string_lossy()
                .into_owned(),
            campaign: MIXER_CAMPAIGN.to_owned(),
        };
        let state = self.state.clone();
        let observer: crate::mixer_startpos::ProgressObserver = Arc::new(move |progress| {
            log::info!("{}", progress.log);
            let toast = serde_json::json!({ "type": "info", "messages": [progress.message], "startTime": super::super::log::now_ms() });
            state.send_to_main("addToast", &toast);
        });
        let ctx = self.backend.standalone_context();
        let run = crate::mixer_startpos::trim_observed(ctx.clone(), args, Some(observer));
        let outcome = tokio::select! {
            result = tokio::time::timeout(self.env.mixer_timeout, run) => match result {
                Ok(result) => result,
                Err(_) => {
                    ctx.cancel();
                    Err(crate::error::CommandError::internal("Timed out building the Mixer startpos"))
                }
            },
            () = self.token.cancelled() => {
                ctx.cancel();
                Err(crate::error::CommandError::cancelled())
            }
        };
        match outcome {
            Ok(result) => {
                if let Some(toast) = &result.toast {
                    self.toast("info", toast);
                }
                for line in &result.logs {
                    log::info!("{line}");
                }
                result.path
            }
            Err(error) => {
                log::error!("Failed to trim Mixer startpos: {}", error.message);
                self.toast("warning", MIXER_FAILED_MESSAGE);
                None
            }
        }
    }

    /// `writeLaunchOptionPack`: the lock check, the write, and the retry/terminate loop.
    async fn write_option_pack(
        &mut self,
        pack_path: &Path,
        args: WriteOptionPackArgs,
        game: PackGame,
        process_name: &'static str,
    ) -> WriteOutcome {
        for attempt in 0..OPTION_PACK_MAX_ATTEMPTS {
            let (path, write_args) = (pack_path.to_owned(), args.clone());
            let result = self
                .backend
                .spawn_cpu(
                    move || -> Result<(bool, Option<String>), crate::error::CommandError> {
                        // `tryOpenFile`: opened for reading and writing, closed again; a missing file is fine.
                        match std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(&path)
                        {
                            Ok(file) => drop(file),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                            Err(error) => {
                                return Err(crate::error::CommandError::new(
                                    crate::config_io::error_code(&error)
                                        .unwrap_or_else(|| "IO".to_owned()),
                                    launch_packs::io_error(error, "open", &path).message,
                                ))
                            }
                        }
                        launch_packs::write_pack(&path, game, &write_args)
                            .map(|result| (result.written, result.notice))
                    },
                )
                .await;
            let error = match result {
                Ok(Ok((written, notice))) => {
                    if let Some(notice) = notice {
                        self.toast("warning", &notice);
                    }
                    return if written {
                        WriteOutcome::Written
                    } else {
                        WriteOutcome::NothingToWrite
                    };
                }
                Ok(Err(error)) | Err(error) => error,
            };
            if !is_lock_error(&error) {
                self.report_error(&format!(
                    "Could not write the launch option pack, starting without it: {}",
                    error.message
                ));
                return WriteOutcome::Error;
            }
            tokio::time::sleep(self.env.option_pack_retry_delay).await;
            if attempt == 0 {
                self.toast("info", "Game still closing, retrying...");
                self.env.at("option-pack-retry");
            }
            if attempt == OPTION_PACK_MAX_ATTEMPTS - 1 {
                self.terminate_game(process_name);
            }
        }
        WriteOutcome::LockTimeout
    }
}

/// The option pack step of `startGame`. `Err` ends the launch (already logged and cleaned).
async fn option_pack(
    launch: &mut Launch<'_>,
    captured: &Captured,
    options: &Json,
    sorted: &[Json],
    vanilla: &[Json],
    linux_bit: &str,
) -> Result<OptionPackOutcome, StartGameResult> {
    let mut extras = Vec::new();
    let wanted = [
        "isMakeUnitsGeneralsEnabled",
        "isScriptLoggingEnabled",
        "isSkipIntroMoviesEnabled",
        "isAutoStartCustomBattleEnabled",
        "isAutoStartNewCampaignEnabled",
        "isRemoveUnusedMixerFactionsEnabled",
        "isLuaSocketEnabled",
    ]
    .iter()
    .any(|key| option(options, key));
    if !wanted {
        return Ok(OptionPackOutcome {
            extras,
            temp_pack_path: None,
        });
    }
    let user_data = launch.user_data();
    let exe_dir = launch.state.facts().map(|f| f.exe_dir).unwrap_or_default();

    let mut lua_loader: Option<String> = None;
    if option(options, "isLuaSocketEnabled") {
        let source = lua_socket_dll_source(launch.env, &exe_dir);
        let (data, platform) = (user_data.clone(), launch.env.platform);
        let prepared = launch
            .backend
            .spawn_cpu(move || {
                ensure_lua_socket_dll(&data, &source)
                    .map(|dll| lua_socket_loader_script(&dll.to_string_lossy(), platform))
            })
            .await;
        match prepared {
            Ok(Ok(script)) => lua_loader = Some(script),
            Ok(Err(error)) => return Err(luasocket_failed(launch, &error).await),
            Err(error) => return Err(luasocket_failed(launch, &error.message).await),
        }
    }
    launch.log("making temp dir");
    let temp_packs = user_data.join("tempPacks");
    if let Err(error) = std::fs::create_dir_all(&temp_packs) {
        return Err(launch
            .abort_quietly(&format!(
                "Could not create {}: {error}",
                temp_packs.display()
            ))
            .await);
    }
    launch.log("getting start game dbs");
    let pack_game = PackGame::from_id(&captured.game);
    let mut units_as_generals: Option<String> = None;
    if option(options, "isMakeUnitsGeneralsEnabled") {
        launch.toast("info", "loc:processingMods");
        if let Some(pack_game) = pack_game {
            let combined: Vec<(String, String)> = sorted
                .iter()
                .chain(vanilla)
                .map(|m| (text(m, "path"), text(m, "name")))
                .collect();
            let schema_path = launch.schema_path(&captured.game);
            let entry = launch
                .backend
                .spawn_cpu(move || {
                    let packs: Vec<PackPermissionTables> = combined
                        .iter()
                        .filter_map(|(path, _)| read_permission_tables(path, pack_game))
                        .collect();
                    let schema = Schema::load_zst(&schema_path)
                        .map_err(|error| log::error!("units as generals: {}", error.0))
                        .ok()?;
                    let versions = schema
                        .versions("units_custom_battle_permissions_tables")?
                        .to_vec();
                    let enabled: Vec<String> =
                        combined.iter().map(|(path, _)| path.clone()).collect();
                    units_as_generals_entry(&packs, &enabled, &|file_version| {
                        resolve_parsed_version(&versions, file_version).cloned()
                    })
                })
                .await;
            units_as_generals = entry
                .ok()
                .flatten()
                .map(|bytes| crate::packs::base64(&bytes));
        }
    }
    let mixer_path = if option(options, "isRemoveUnusedMixerFactionsEnabled") {
        launch
            .trimmed_mixer_startpos(sorted, vanilla, &user_data)
            .await
    } else {
        None
    };
    launch.log("writing start game pack");
    let auto_start = option(options, "isAutoStartCustomBattleEnabled")
        || option(options, "isAutoStartNewCampaignEnabled");
    let args = WriteOptionPackArgs {
        path_units: Vec::new(),
        game: captured.game.clone(),
        flags: OptionPackFlags {
            skip_intro_movies: option(options, "isSkipIntroMoviesEnabled"),
            script_logging: option(options, "isScriptLoggingEnabled"),
            auto_start_custom_battle: option(options, "isAutoStartCustomBattleEnabled"),
            auto_start_new_campaign: option(options, "isAutoStartNewCampaignEnabled"),
        },
        auto_start_scripts: auto_start.then(auto_start_scripts),
        mixer_startpos_path: mixer_path,
        lua_socket_loader: lua_loader,
        units_as_generals_base64: units_as_generals,
    };
    let process_name = games::process_name(&captured.game).unwrap_or_default();
    let mut temp_pack_path = None;
    let outcome = match pack_game {
        Some(pack_game) => {
            let pack_path = temp_packs.join(OPTION_PACK_NAME);
            temp_pack_path = Some(pack_path.clone());
            launch
                .write_option_pack(&pack_path, args, pack_game, process_name)
                .await
        }
        None => WriteOutcome::Error,
    };
    let mut written_pack = None;
    match outcome {
        WriteOutcome::Written => {
            launch.log("done writing temp pack");
            written_pack = temp_pack_path.take();
            extras.push(ExtraModListLine::Directory {
                path_units: format!("{linux_bit}{}", temp_packs.to_string_lossy())
                    .encode_utf16()
                    .collect(),
            });
            extras.push(ExtraModListLine::Mod {
                name_units: OPTION_PACK_NAME.encode_utf16().collect(),
            });
        }
        WriteOutcome::NothingToWrite => {
            launch.log("nothing to write in temp pack, leaving it out of the mod list");
        }
        WriteOutcome::LockTimeout | WriteOutcome::Error => {
            launch.log("gave up trying to write temp pack");
        }
    }
    Ok(OptionPackOutcome {
        extras,
        temp_pack_path: written_pack,
    })
}

async fn luasocket_failed(launch: &mut Launch<'_>, error: &str) -> StartGameResult {
    let message = format!("LuaSocket could not be prepared: {error}");
    launch.report_error(&message);
    launch.clean_staging_after_failed_launch().await;
    StartGameResult::failed(message)
}

// ---------------------------------------------------------------------------------------------------------------
// Data overwrite packs

/// A pack `prepareLaunchOverwritePacks` wrote.
#[derive(Clone)]
pub(super) struct OverwritePack {
    pub source_path: String,
    pub name: String,
    pub target_path: String,
}

enum OverwriteFailure {
    /// `UnreadableOverwriteTargetError`: the message is shown as it is.
    Refused(String),
    /// Any other failure while writing one pack.
    Failed(String),
}

fn schema_versions_for(schema: &Schema, table: &str) -> Vec<OverwritePreflightVersion> {
    let Some((_, db_name, _)) = crate::packs::parse_db_table_path(table) else {
        return Vec::new();
    };
    schema
        .versions(db_name)
        .unwrap_or_default()
        .iter()
        .map(|version| {
            let unsupported = version
                .fields
                .iter()
                .find_map(|field| match &field.field_type {
                    FieldType::Unknown(name) => Some(name.clone()),
                    _ => None,
                });
            let fields: Vec<serde_json::Value> = version
                .fields
                .iter()
                .map(|field| {
                    serde_json::json!({
                        "name": field.name,
                        "field_type": field.field_type.name(),
                        "is_key": field.is_key,
                    })
                })
                .collect();
            OverwritePreflightVersion {
                version: version.version,
                schema_json: unsupported.is_none().then(|| {
                    serde_json::json!({ "version": version.version, "fields": fields }).to_string()
                }),
                unsupported_type: unsupported,
            }
        })
        .collect()
}

/// The viewer's plain cell of a parsed one (`getPlainPackData`).
fn plain_cell(value: &CellValue) -> OverwriteCell {
    match value {
        CellValue::Boolean(byte) => OverwriteCell::Bool(*byte != 0),
        CellValue::OptionalStringU8(_) => {
            let text = db::cell_view::cell_text(value);
            OverwriteCell::Text(if text == "0" { String::new() } else { text })
        }
        other => OverwriteCell::Text(db::cell_view::cell_text(other)),
    }
}

const LOC_OVERWRITE_REFUSED: &str = "localisation (.loc) tables cannot be overwritten";

/// `createOverwritePack`: the copy of `source` with the targeted tables rebuilt. `Ok((written, skipped))`.
fn create_overwrite_pack(
    source: &Path,
    target: &Path,
    overwrites: &[Json],
    game: &str,
    schema: &Schema,
) -> Result<(bool, Vec<(String, String)>), OverwriteFailure> {
    let mut skipped: Vec<(String, String)> = Vec::new();
    if overwrites.is_empty() {
        return Ok((false, skipped));
    }
    let pack_game = PackGame::from_id(game)
        .ok_or_else(|| OverwriteFailure::Failed(format!("Unknown game: {game}")))?;
    let mut table_names: Vec<String> = Vec::new();
    for overwrite in overwrites {
        let name = text(overwrite, "packFilePath");
        if !table_names.contains(&name) {
            table_names.push(name);
        }
    }
    let source_text = source.to_string_lossy().into_owned();
    let reader = PackReader::open(&source_text, pack_game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|error| OverwriteFailure::Failed(error.0))?;
    // Checked on this read too, in case the file changed since the launch preflight. Nothing is written yet.
    let targets: Vec<OverwritePreflightTarget> = table_names
        .iter()
        .filter_map(|name| {
            let versions = schema_versions_for(schema, name);
            (!versions.is_empty()).then(|| OverwritePreflightTarget {
                name: name.clone(),
                versions,
            })
        })
        .collect();
    let base_name = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    match launch_packs::overwrite_preflight(OverwritePreflightArgs {
        path: source_text.clone(),
        name: base_name.clone(),
        game: game.to_owned(),
        targets,
    }) {
        Ok(Some(refusal)) => return Err(OverwriteFailure::Refused(refusal)),
        Ok(None) => {}
        Err(error) => return Err(OverwriteFailure::Failed(error.message)),
    }
    let entries = &reader.index().entries;
    for table in &table_names {
        if !entries.iter().any(|entry| &entry.name == table) {
            skipped.push((
                table.clone(),
                "the table no longer exists in the mod".to_owned(),
            ));
        }
    }
    let unprepared = "its table data could not be prepared";
    let mut replacements: Vec<(String, Vec<u8>, Option<u32>)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if !table_names.contains(&entry.name) {
            continue;
        }
        if entry.name.to_lowercase().ends_with(".loc") {
            skipped.push((entry.name.clone(), LOC_OVERWRITE_REFUSED.to_owned()));
            continue;
        }
        let versions = crate::packs::parse_db_table_path(&entry.name)
            .and_then(|(_, db_name, _)| schema.versions(db_name))
            .unwrap_or_default();
        let bytes = reader
            .read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
            .map_err(|error| OverwriteFailure::Failed(error.0))?;
        let parsed = db::read_preamble(&bytes).ok().and_then(|preamble| {
            let version = resolve_parsed_version(versions, preamble.version)?;
            let table = db::parse_db_table_gui(&bytes, version).ok()?;
            Some((preamble, version, table))
        });
        let Some((preamble, version, table)) = parsed else {
            skipped.push((entry.name.clone(), unprepared.to_owned()));
            continue;
        };
        let rules: Vec<OverwriteRowRule> = overwrites
            .iter()
            .filter(|overwrite| text(overwrite, "packFilePath") == entry.name)
            .map(|overwrite| {
                serde_json::from_str::<OverwriteRowRule>(&overwrite.to_json_string()).map_err(
                    |error| {
                        OverwriteFailure::Failed(format!(
                            "Unsupported data overwrite for {}: {error}",
                            entry.name
                        ))
                    },
                )
            })
            .collect::<Result<_, _>>()?;
        let rows = table
            .rows
            .iter()
            .map(|row| row.iter().map(|cell| plain_cell(&cell.value)).collect())
            .collect();
        let encoded = launch_packs::encode_overwrite_rows(EncodeOverwriteRowsArgs {
            field_types: version
                .fields
                .iter()
                .map(|field| field.field_type.name().to_owned())
                .collect(),
            rows,
            rules,
        })
        .map_err(|error| OverwriteFailure::Failed(error.message))?;
        let row_bytes =
            crate::buildings::base64_decode(&encoded.bytes_base64).ok_or_else(|| {
                OverwriteFailure::Failed("The overwrite rows are not valid base64".to_owned())
            })?;
        // The table's own header bytes (guid/version markers and flag byte) are written back unchanged, then the count.
        let mut replacement = bytes[..preamble.bytes_len].to_vec();
        replacement.extend_from_slice(&(encoded.row_count as i32).to_le_bytes());
        replacement.extend_from_slice(&row_bytes);
        replacements.push((entry.name.clone(), replacement, entry.file_name_hash));
    }
    if replacements.is_empty() {
        return Ok((false, skipped));
    }
    let sorted = entries
        .windows(2)
        .all(|pair| compare_packed_file_names(&pair[0].name, &pair[1].name).is_le());
    let in_index_order = entries
        .windows(2)
        .all(|pair| pair[0].start_pos <= pair[1].start_pos);
    if !sorted && !in_index_order {
        return Err(OverwriteFailure::Failed(format!(
            "Pack write could not run natively: the entries of {base_name} are neither sorted by name nor in index order"
        )));
    }
    drop(reader);
    launch_packs::write_overwrite_copy_pack(source, target, replacements, sorted)
        .map_err(|error| OverwriteFailure::Failed(error.message))?;
    Ok((true, skipped))
}

/// `describeSkippedOverwrites`.
fn describe_skipped(mod_name: &str, skipped: &[(String, String)], written: bool) -> String {
    let tables = skipped
        .iter()
        .map(|(table, reason)| format!("{table} ({reason})"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Data overwrites for {mod_name} were skipped for {tables}.{}",
        if written {
            ""
        } else {
            " No overwrite pack was made; the original mod is loaded."
        }
    )
}

/// `prepareLaunchOverwritePacks`: every mod's targeted tables are read first, and nothing is created unless none is
/// partly read or undecodable. `Err(message)` is a refusal.
fn prepare_overwrite_packs(
    mods: &[(String, String)],
    overwrites: &HashMap<String, Vec<Json>>,
    directory: &Path,
    game: &str,
    schema: &Schema,
) -> Result<(Vec<OverwritePack>, Vec<String>), String> {
    for (path, name) in mods {
        let Some(rules) = overwrites.get(path).filter(|rules| !rules.is_empty()) else {
            continue;
        };
        let mut tables: Vec<String> = Vec::new();
        for rule in rules {
            let table = text(rule, "packFilePath");
            if !tables.contains(&table) {
                tables.push(table);
            }
        }
        let targets: Vec<OverwritePreflightTarget> = tables
            .iter()
            .filter_map(|table| {
                let versions = schema_versions_for(schema, table);
                (!versions.is_empty()).then(|| OverwritePreflightTarget {
                    name: table.clone(),
                    versions,
                })
            })
            .collect();
        let checked = launch_packs::overwrite_preflight(OverwritePreflightArgs {
            path: path.clone(),
            name: Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            game: game.to_owned(),
            targets,
        });
        match checked {
            Ok(Some(refusal)) => return Err(refusal),
            Ok(None) => {}
            Err(error) => {
                return Err(format!(
                    "Could not read {name} to check its data overwrites: {}",
                    error.message
                ))
            }
        }
    }
    if !directory.exists() {
        std::fs::create_dir_all(directory).map_err(|error| {
            format!(
                "Could not write the data overwrite pack for {}: {error}",
                mods.first().map(|m| m.1.as_str()).unwrap_or_default()
            )
        })?;
    }
    let mut packs: Vec<OverwritePack> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for (path, name) in mods {
        let target = directory.join(name);
        let rules = overwrites.get(path).cloned().unwrap_or_default();
        let outcome = create_overwrite_pack(Path::new(path), &target, &rules, game, schema);
        let (written, skipped) = match outcome {
            Ok(done) => done,
            Err(failure) => {
                // The launch must not go on with a missing or partial overwrite pack, nor leave this call's earlier ones.
                for pack in &packs {
                    let _ = std::fs::remove_file(&pack.target_path);
                }
                return Err(match failure {
                    OverwriteFailure::Refused(message) => message,
                    OverwriteFailure::Failed(reason) => {
                        log::error!("{reason}");
                        format!("Could not write the data overwrite pack for {name}: {reason}")
                    }
                });
            }
        };
        if !skipped.is_empty() {
            warnings.push(describe_skipped(name, &skipped, written));
        }
        if !written {
            // An overwrite pack from an earlier launch must not shadow the original mod.
            if std::fs::metadata(&target).is_ok_and(|meta| meta.is_file()) {
                let _ = std::fs::remove_file(&target);
            }
            continue;
        }
        packs.push(OverwritePack {
            source_path: path.clone(),
            name: name.clone(),
            target_path: target.to_string_lossy().into_owned(),
        });
    }
    Ok((packs, warnings))
}

// ---------------------------------------------------------------------------------------------------------------
// The step

/// What the pack preparation hands back to the orchestrator.
pub(super) struct Prepared {
    /// The enabled mods after the modding-folder packs replaced theirs (what flows read).
    pub sorted_mods: Vec<Json>,
    /// The mods that load as themselves: without a data overwrite, or whose overwrite pack was not made.
    pub mods_to_load: Vec<Json>,
    pub extras: Vec<ExtraModListLine>,
    /// Overwrite packs, held back until flows have decided which packs they replace (`overwriteModEntries`).
    pub overwrite_entries: Vec<OverwritePack>,
    /// Original pack path -> the overwrite copy a flow should read in its place.
    pub pack_path_substitutes: HashMap<String, String>,
    #[allow(dead_code)] // Read by the pack preparation only.
    pub vanilla_mods: Vec<Json>,
    /// The option pack, when it was written (`startGameTempPackPath`, read by the native patch launch).
    pub temp_pack_path: Option<PathBuf>,
}

/// Modding-folder packs, the option pack and the overwrite packs, in `startGame` order. `Err` is the finished launch.
pub(super) async fn prepare_packs(
    launch: &mut Launch<'_>,
    captured: &Captured,
    options: &mut Json,
    sorted: Vec<Json>,
) -> Result<Prepared, StartGameResult> {
    let linux_bit = if launch.env.platform == LaunchPlatform::Linux {
        "Z:"
    } else {
        ""
    };
    let sorted = modding_folder_packs(launch, captured, options, sorted).await?;
    let vanilla_mods = vanilla_pack_mods(&captured.game, &captured.data_folder);
    let mut extras: Vec<ExtraModListLine> = Vec::new();
    let option_outcome =
        option_pack(launch, captured, options, &sorted, &vanilla_mods, linux_bit).await?;
    extras.extend(option_outcome.extras);

    // Data overwrites: mods with overwrites leave the normal list (JS truthiness: an empty array counts).
    let overwrites: HashMap<String, Vec<Json>> = options
        .get("packDataOverwrites")
        .and_then(Json::as_obj)
        .map(|object| {
            object
                .iter()
                .filter(|(_, value)| value.is_truthy())
                .map(|(path, value)| (path.clone(), value.as_arr().cloned().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    let with_overwrites: Vec<&Json> = sorted
        .iter()
        .filter(|m| overwrites.contains_key(&text(m, "path")))
        .collect();
    let mut mods_to_load: Vec<Json> = sorted
        .iter()
        .filter(|m| !overwrites.contains_key(&text(m, "path")))
        .cloned()
        .collect();
    let mut overwrite_entries: Vec<OverwritePack> = Vec::new();
    let mut pack_path_substitutes: HashMap<String, String> = HashMap::new();
    if !with_overwrites.is_empty() {
        let directory = Path::new(&captured.game_path).join(OVERWRITES_FOLDER);
        let mods: Vec<(String, String)> = with_overwrites
            .iter()
            .map(|m| (text(m, "path"), text(m, "name")))
            .collect();
        let (schema_path, game, dir) = (
            launch.schema_path(&captured.game),
            captured.game.clone(),
            directory.clone(),
        );
        let prepared = launch
            .backend
            .spawn_cpu(move || {
                let schema = Schema::load_zst(&schema_path).unwrap_or_else(|error| {
                    log::error!("overwrite packs: {}", error.0);
                    Schema::default()
                });
                prepare_overwrite_packs(&mods, &overwrites, &dir, &game, &schema)
            })
            .await;
        let (packs, warnings) = match prepared {
            Ok(Ok(done)) => done,
            Ok(Err(message)) => return Err(overwrite_refused(launch, &message).await),
            Err(error) => return Err(overwrite_refused(launch, &error.message).await),
        };
        for warning in &warnings {
            log::warn!("{warning}");
            launch.toast("warning", warning);
        }
        let overwritten: HashSet<&str> = packs.iter().map(|p| p.source_path.as_str()).collect();
        // A mod whose targeted tables are all gone got no overwrite pack: it loads as the original mod.
        mods_to_load = sorted
            .iter()
            .filter(|m| {
                let path = text(m, "path");
                !with_overwrites.iter().any(|w| text(w, "path") == path)
                    || !overwritten.contains(path.as_str())
            })
            .cloned()
            .collect();
        extras.push(ExtraModListLine::Directory {
            path_units: format!("{linux_bit}{}", with_trailing_separator(&directory))
                .encode_utf16()
                .collect(),
        });
        for pack in packs {
            // Flows must read this copy, not the original, or they would work from data the user already edited away.
            pack_path_substitutes.insert(pack.source_path.clone(), pack.target_path.clone());
            overwrite_entries.push(pack);
        }
    }
    Ok(Prepared {
        sorted_mods: sorted,
        mods_to_load,
        extras,
        overwrite_entries,
        pack_path_substitutes,
        vanilla_mods,
        temp_pack_path: option_outcome.temp_pack_path,
    })
}

async fn overwrite_refused(launch: &mut Launch<'_>, message: &str) -> StartGameResult {
    launch.report_error(message);
    launch.clean_staging_after_failed_launch().await;
    StartGameResult::failed(message)
}
