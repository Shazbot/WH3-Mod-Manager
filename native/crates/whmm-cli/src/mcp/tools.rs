//! The tools: one for each operation, with the descriptions of `server.ts` and the input schemas of the operations.
use whmm_automation::requests::{operations, request_schema};
use whmm_automation::schema::{input_schema, validate, Object};
use whmm_automation::{Json, JsonObject, Value};

/// Tools that change the user's mod list or start the game; there only with `--allow-game-control`.
const GAME_CONTROL: [&str; 3] = ["mods_set", "game_launch", "game_stop"];

const DESCRIPTIONS: [(&str, &str); 31] = [
    (
        "pack_extract",
        "Extract selected folders from ordered packs or vanilla game data, exporting supported DB/LOC tables as RPFM TSV or raw payloads. Skips unreadable or malformed payloads and reports failures while continuing.",
    ),
    (
        "pack_info",
        "Read WH3 pack header, dependencies, index, and trailer metadata.",
    ),
    (
        "pack_list_files",
        "List internal paths in a WH3 pack with bounded pagination and optional path filters.",
    ),
    (
        "pack_read_file",
        "Read or explicitly extract one raw or decompressed pack payload.",
    ),
    (
        "pack_search",
        "Search packed filenames, supported text payloads, and typed DB values with a result limit.",
    ),
    (
        "pack_read_table",
        "Read a DB or LOC table with schema metadata and bounded pagination.",
    ),
    (
        "pack_query_table",
        "Filter, sort, and project DB or LOC rows using schema-typed values.",
    ),
    (
        "pack_create",
        "Create a WH3 mod or movie pack with optional dependencies and files.",
    ),
    (
        "pack_write_files",
        "Add, replace, or remove pack files into a validated output pack.",
    ),
    (
        "pack_patch_table",
        "Insert, update, or delete DB or LOC rows in a copy-on-write output pack.",
    ),
    (
        "pack_validate",
        "Validate pack structure, RMV2 models, and optional logical payloads; optionally compare target diagnostics with a baseline pack.",
    ),
    (
        "pack_clone",
        "Clone a pack byte-for-byte, optionally verifying its SHA-256 hash.",
    ),
    (
        "pack_diff",
        "Compare two packs by logical file hashes, exact-content moves, DDS mip pixels, and supported DB, LOC, XML-reference, and RMV2 semantics; optionally report affected units from both states.",
    ),
    (
        "asset_resolve_references",
        "Resolve asset and DB row roots into a bounded forward reference graph.",
    ),
    (
        "asset_find_references",
        "Scan explicit packs for reverse references to an asset or DB table.",
    ),
    (
        "asset_users",
        "Find unit, mount, engine, character-uniform, and dependent visual users of one asset with evidence. Supports exact unit-key and normalized root-path filters, bounded graph budgets, and separate usage and metadata coverage.",
    ),
    (
        "pack_subset",
        "Create a subset pack from selected files or DB rows and a declared dependency closure.",
    ),
    (
        "localization_lookup",
        "Look up translated text, localization keys, and schema-verified DB keys in explicit packs.",
    ),
    (
        "unit_resolve",
        "Resolve unit keys, names, variants, or VMD paths to roster cultures, factions, campaign recruitment rules, visuals, character art, and optimizer metadata with source evidence.",
    ),
    (
        "pack_texture_inspect",
        "Inspect DDS format, dimensions, surfaces, and mip payload ranges; optionally export a selected stored mip as a PNG preview.",
    ),
    (
        "pack_textures",
        "Inventory target or effective DDS files with bounded paging and full texture totals.",
    ),
    (
        "rigid_inspect",
        "Inspect registered RMV2 headers, LODs, parts, materials, textures, UV ranges, and parameters.",
    ),
    (
        "asset_materials",
        "Trace each selected direct or WSModel loader context to RMV2 parts and report declared material textures with load-order resolution.",
    ),
    (
        "rigid_patch",
        "Edit registered RMV2 texture slots, same-layout material types, and supported alpha parameters into a single-model MOD pack.",
    ),
    (
        "app_status",
        "Report whether the WHMM app is running, its current game, whether the game is running, and whether a launch is in progress.",
    ),
    (
        "mods_list",
        "List the mods in the running WHMM app with enabled state, load order, Workshop ID, and saved preset names. Starts WHMM unless startApp is false.",
    ),
    (
        "presets_list",
        "List the saved mod presets in the running WHMM app with mod count, enabled count, missing (not installed) count, and which was last selected. Read-only. Starts WHMM unless startApp is false.",
    ),
    (
        "presets_get",
        "Describe one saved preset in the running WHMM app: enabledMods (load order if applied now, including always-enabled mods) and every preset entry in order with enabled state, installed state, on-disk pack path, display name, Workshop ID, author, categories, and source. Read-only. Starts WHMM unless startApp is false.",
    ),
    (
        "mods_set",
        "Change which mods are enabled in the running WHMM app: apply a preset, enable exactly a set (only), enable/disable mods by pack name, Workshop ID, or display name, or set the load order (order: listed mods are enabled and load first in that sequence; other manual positions are cleared). Returns enabledMods in load order. Saves like a UI change; use dryRun to preview.",
    ),
    (
        "game_launch",
        "Launch the game through the running WHMM app, optionally applying a mod selection first (temporary keeps the saved mod list unchanged) and loading a save. Waits until the game process starts or the launch fails. With restart, a running game is force-stopped first (after the request is validated) instead of refusing.",
    ),
    (
        "game_stop",
        "Force-stop the running game through WHMM (like its terminate button; unsaved progress is lost) and wait until it has exited and WHMM's post-exit cleanup has finished.",
    ),
];

pub struct Tools {
    allow_game_control: bool,
}

impl Tools {
    pub fn new(allow_game_control: bool) -> Self {
        Self { allow_game_control }
    }

    fn has(&self, name: &str) -> bool {
        self.allow_game_control || !GAME_CONTROL.contains(&name)
    }

    /// The result of `tools/list`, in the order of the operations.
    pub fn list(&self) -> Value {
        let tools: Vec<Value> = operations()
            .iter()
            .filter(|(name, _)| self.has(name))
            .map(|(name, schema)| {
                let description = DESCRIPTIONS
                    .iter()
                    .find(|(tool, _)| tool == name)
                    .map_or("", |(_, text)| *text);
                whmm_automation::object!(
                    "name" => *name,
                    "description" => description,
                    "inputSchema" => &input_schema(schema),
                )
            })
            .collect();
        whmm_automation::object!("tools" => tools)
    }

    /// The operation and its request: the arguments checked as the SDK checks them (the fields only, without the
    /// rules that need two of them), with the defaults and the operation name. `None` for no such tool; an error text
    /// for arguments that do not fit.
    pub fn request(
        &self,
        name: &str,
        arguments: &Json,
    ) -> Option<Result<(&'static str, JsonObject), String>> {
        let (name, _) = operations()
            .iter()
            .find(|(tool, _)| *tool == name && self.has(tool))?;
        let schema = request_schema(name)?;
        let fields = Object::new(
            schema
                .fields
                .iter()
                .filter(|field| field.name != "operation")
                .cloned()
                .collect(),
        );
        Some(match validate(&fields, arguments) {
            Ok(mut request) => {
                request.insert("operation", Json::Str(name.to_string()));
                Ok((*name, request))
            }
            Err(issues) => {
                let texts: Vec<String> = issues.iter().map(|issue| issue.text()).collect();
                Err(format!(
                    "Input validation error: Invalid arguments for tool {name}: {}",
                    texts.join(", ")
                ))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_has_a_description() {
        for (name, _) in operations() {
            assert!(DESCRIPTIONS.iter().any(|(tool, _)| tool == name), "{name}");
        }
        assert_eq!(operations().len(), DESCRIPTIONS.len());
    }
}
