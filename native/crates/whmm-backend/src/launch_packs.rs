//! Launch option pack writer (C6a part 2): the `!!!!out.pack` the game loads first (units as generals, skipped intro
//! movies, script logging, auto-start scripts, LuaSocket loader, Mixer startpos). TypeScript keeps the launch order,
//! the lock check and retries (`src/launchOptionPack.ts`), reading the options, the Mixer worker and building the
//! units-as-generals entry bytes from the in-memory pack data; this module owns the container (header, index, data),
//! the entry order and the fixed entries. Bytes are pinned by `test/optionPackGoldens.node.test.ts`.
//!
//! The index size is name + NUL + 4 bytes per entry, plus the one-byte compression flag only for games that have it
//! (`PackGame::supports_compression`); PFH3/PFH4 packs have no flag, so counting it made them unreadable.

use std::io::Write;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::buildings::base64_decode;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;
use whmm_core::pack::PackGame;

/// What the game never plays: a minimal valid CAMV/VP8 movie (`emptyMovie` in `src/helperPackData.ts`).
const EMPTY_MOVIE: &[u8] = include_bytes!("launch_packs/empty_movie.bin");

const UNITS_AS_GENERALS_ENTRY: &str = "db\\units_custom_battle_permissions_tables\\!!!!whmm_out";
const SCRIPT_LOGGING_ENTRY: &str = "script\\enable_console_logging";
const LUASOCKET_ENTRY: &str = "script\\_lib\\mod\\whmm_luasocket_late_loader.lua";
const MIXER_STARTPOS_ENTRY: &str = "campaigns\\wh3_main_combi\\startpos.esf";
const AUTO_CUSTOM_BATTLE_ENTRY: &str = "script\\frontend\\mod\\pj_auto_custom_battles.lua";
const AUTO_NEW_CAMPAIGN_ENTRY: &str = "script\\frontend\\mod\\pj_auto_new_campaign.lua";
const AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY: &str = "script\\campaign\\mod\\pj_auto_new_campaign_continue.lua";

/// `gameToIntroMovies` (`src/supportedGames.ts`); every other game has none.
fn intro_movies(game: PackGame) -> &'static [&'static str] {
    match game {
        PackGame::Wh3 => &[
            "movies\\epilepsy_warning\\epilepsy_warning_en.ca_vp8",
            "movies\\gam_int.ca_vp8",
            "movies\\startup_movie_01.ca_vp8",
            "movies\\startup_movie_02.ca_vp8",
            "movies\\startup_movie_03.ca_vp8",
            "movies\\startup_movie_04.ca_vp8",
        ],
        PackGame::ThreeKingdoms => &["movies\\startup_movie_01.ca_vp8", "movies\\startup_movie_02.ca_vp8"],
        _ => &[],
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptionPackFlags {
    pub skip_intro_movies: bool,
    pub script_logging: bool,
    pub auto_start_custom_battle: bool,
    pub auto_start_new_campaign: bool,
}

/// The auto-start Lua texts (they stay in `src/helperPackData.ts`); TypeScript sends all three when either auto-start
/// option is on and Rust picks by the option rules.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AutoStartScripts {
    pub custom_battle: String,
    pub new_campaign: String,
    pub new_campaign_continue: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteOptionPackArgs {
    pub path_units: Vec<u16>,
    /// A `packGames` id.
    pub game: String,
    pub flags: OptionPackFlags,
    pub auto_start_scripts: Option<AutoStartScripts>,
    /// Trimmed Mixer startpos bytes (base64). An empty one is still an entry.
    pub mixer_startpos_base64: Option<String>,
    /// LuaSocket loader script text; empty means none.
    pub lua_socket_loader: Option<String>,
    /// The already serialised units-as-generals entry (guid and version blocks plus fields), base64.
    pub units_as_generals_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteOptionPackResult {
    pub written: bool,
}

fn invalid(message: impl Into<String>) -> CommandError {
    CommandError::invalid_args(message)
}

fn decode(label: &str, text: &str) -> Result<Vec<u8>, CommandError> {
    base64_decode(text).ok_or_else(|| invalid(format!("{label} is not valid base64")))
}

/// The entries in the order `writeStartGamePack` always used.
fn build_entries(game: PackGame, args: &WriteOptionPackArgs) -> Result<Vec<(&'static str, Vec<u8>)>, CommandError> {
    let mut entries: Vec<(&'static str, Vec<u8>)> = Vec::new();
    if let Some(script) = args.lua_socket_loader.as_deref().filter(|s| !s.is_empty()) {
        entries.push((LUASOCKET_ENTRY, script.as_bytes().to_vec()));
    }
    if let Some(bytes) = &args.units_as_generals_base64 {
        entries.push((UNITS_AS_GENERALS_ENTRY, decode("unitsAsGeneralsBase64", bytes)?));
    }
    if args.flags.skip_intro_movies {
        for name in intro_movies(game) {
            entries.push((name, EMPTY_MOVIE.to_vec()));
        }
    }
    if args.flags.script_logging {
        entries.push((SCRIPT_LOGGING_ENTRY, vec![0]));
    }
    // Both scripts drive the main menu; custom battle wins if an old config has both on.
    if args.flags.auto_start_custom_battle || args.flags.auto_start_new_campaign {
        let scripts = args
            .auto_start_scripts
            .as_ref()
            .ok_or_else(|| invalid("autoStartScripts is required when an auto-start option is on"))?;
        if args.flags.auto_start_custom_battle {
            entries.push((AUTO_CUSTOM_BATTLE_ENTRY, scripts.custom_battle.as_bytes().to_vec()));
        } else {
            entries.push((AUTO_NEW_CAMPAIGN_ENTRY, scripts.new_campaign.as_bytes().to_vec()));
            entries.push((AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY, scripts.new_campaign_continue.as_bytes().to_vec()));
        }
    }
    if let Some(startpos) = &args.mixer_startpos_base64 {
        entries.push((MIXER_STARTPOS_ENTRY, decode("mixerStartposBase64", startpos)?));
    }
    Ok(entries)
}

/// The whole pack, or `None` when there are no entries.
fn build_pack(game: PackGame, entries: &[(&'static str, Vec<u8>)]) -> Result<Option<Vec<u8>>, CommandError> {
    if entries.is_empty() {
        return Ok(None);
    }
    let too_big = || invalid("The option pack is too large");
    let entry_overhead = 1 + 4 + usize::from(game.supports_compression());
    let index_size: usize = entries.iter().map(|(name, _)| name.len() + entry_overhead).sum();
    let mut out = Vec::with_capacity(28 + index_size + entries.iter().map(|(_, data)| data.len()).sum::<usize>());
    out.extend_from_slice(game.signature().as_bytes());
    out.extend_from_slice(&3i32.to_le_bytes()); // byte mask
    out.extend_from_slice(&0i32.to_le_bytes()); // reference file count
    out.extend_from_slice(&0i32.to_le_bytes()); // dependency index size
    out.extend_from_slice(&i32::try_from(entries.len()).map_err(|_| too_big())?.to_le_bytes());
    out.extend_from_slice(&i32::try_from(index_size).map_err(|_| too_big())?.to_le_bytes());
    out.extend_from_slice(&0x7fff_ffffi32.to_le_bytes()); // header buffer
    for (name, data) in entries {
        out.extend_from_slice(&i32::try_from(data.len()).map_err(|_| too_big())?.to_le_bytes());
        if game.supports_compression() {
            out.push(0);
        }
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    for (_, data) in entries {
        out.extend_from_slice(data);
    }
    Ok(Some(out))
}

fn write_pack(path: &std::path::Path, game: PackGame, args: &WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
    let entries = build_entries(game, args)?;
    let Some(bytes) = build_pack(game, &entries)? else {
        return Ok(WriteOptionPackResult { written: false });
    };
    // Same as the Node writer: create or truncate the target and write it in place (atomic output is C6b).
    let io_error = |error: std::io::Error| CommandError::new(error_code(&error).unwrap_or_else(|| "IO".to_owned()), error.to_string());
    let mut file = std::fs::File::create(path).map_err(io_error)?;
    file.write_all(&bytes).map_err(io_error)?;
    Ok(WriteOptionPackResult { written: true })
}

/// Writes the launch option pack, or returns `{ written: false }` without touching the file when no option adds an
/// entry. A write failure is a `CommandError` whose code is the Node errno name (`EBUSY`, `EPERM`/`EACCES`, `ENOENT`...).
#[specta::specta]
pub async fn launch_write_option_pack(ctx: CommandContext, args: WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let game = PackGame::from_id(&args.game).ok_or_else(|| invalid(format!("Unknown game: {}", args.game)))?;
            let path = path_from_units(&args.path_units).ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))?;
            write_pack(&path, game, &args)
        })
        .await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![launch_write_option_pack]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-launch-packs-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(game: &str) -> WriteOptionPackArgs {
        WriteOptionPackArgs {
            path_units: Vec::new(),
            game: game.to_owned(),
            flags: OptionPackFlags::default(),
            auto_start_scripts: None,
            mixer_startpos_base64: None,
            lua_socket_loader: None,
            units_as_generals_base64: None,
        }
    }

    fn scripts() -> AutoStartScripts {
        AutoStartScripts { custom_battle: "CB".into(), new_campaign: "NC".into(), new_campaign_continue: "NCC".into() }
    }

    fn names(args: &WriteOptionPackArgs, game: &str) -> Vec<&'static str> {
        build_entries(PackGame::from_id(game).unwrap(), args).unwrap().into_iter().map(|(name, _)| name).collect()
    }

    fn write(path: &Path, game: &str, mut args: WriteOptionPackArgs) -> Result<WriteOptionPackResult, CommandError> {
        args.game = game.to_owned();
        write_pack(path, PackGame::from_id(game).unwrap(), &args)
    }

    #[test]
    fn nothing_to_write_leaves_the_old_file_alone_and_creates_none() {
        let dir = temp_dir("nothing");
        let existing = dir.join("!!!!out.pack");
        fs::write(&existing, b"PFH5 old pack").unwrap();
        // every way of having nothing: no options, an empty LuaSocket text, a script option on a game without intro movies
        let mut empty_lua = args("wh3");
        empty_lua.lua_socket_loader = Some(String::new());
        let mut no_movies = args("attila");
        no_movies.flags.skip_intro_movies = true;
        for case in [args("wh3"), empty_lua, no_movies] {
            let game = case.game.clone();
            assert_eq!(write(&existing, &game, case.clone()).unwrap(), WriteOptionPackResult { written: false });
            assert_eq!(fs::read(&existing).unwrap(), b"PFH5 old pack");
            let absent = dir.join("absent.pack");
            assert_eq!(write(&absent, &game, case).unwrap(), WriteOptionPackResult { written: false });
            assert!(!absent.exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn entry_order_follows_the_option_pack_rules() {
        let mut all = args("wh3");
        all.flags = OptionPackFlags { skip_intro_movies: true, script_logging: true, auto_start_custom_battle: false, auto_start_new_campaign: true };
        all.auto_start_scripts = Some(scripts());
        all.lua_socket_loader = Some("lua".into());
        all.units_as_generals_base64 = Some("AAEC".into());
        all.mixer_startpos_base64 = Some(String::new());
        let order = names(&all, "wh3");
        assert_eq!(order.first(), Some(&LUASOCKET_ENTRY));
        assert_eq!(order[1], UNITS_AS_GENERALS_ENTRY);
        assert_eq!(&order[2..8], intro_movies(PackGame::Wh3));
        assert_eq!(
            &order[8..],
            [SCRIPT_LOGGING_ENTRY, AUTO_NEW_CAMPAIGN_ENTRY, AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY, MIXER_STARTPOS_ENTRY]
        );
        // custom battle wins over new campaign and adds only its own script
        all.flags.auto_start_custom_battle = true;
        let order = names(&all, "wh3");
        assert!(order.contains(&AUTO_CUSTOM_BATTLE_ENTRY));
        assert!(!order.contains(&AUTO_NEW_CAMPAIGN_ENTRY) && !order.contains(&AUTO_NEW_CAMPAIGN_CONTINUE_ENTRY));
        // an empty startpos is still an entry (a Node Buffer is always truthy); the units entry content is kept as given
        let entries = build_entries(PackGame::Wh3, &all).unwrap();
        assert_eq!(entries.iter().find(|(n, _)| *n == MIXER_STARTPOS_ENTRY).unwrap().1, Vec::<u8>::new());
        assert_eq!(entries.iter().find(|(n, _)| *n == UNITS_AS_GENERALS_ENTRY).unwrap().1, vec![0, 1, 2]);
    }

    #[test]
    fn an_auto_start_option_without_scripts_is_invalid() {
        let mut bad = args("wh3");
        bad.flags.auto_start_new_campaign = true;
        assert_eq!(build_entries(PackGame::Wh3, &bad).unwrap_err().code, crate::error::INVALID_ARGS);
        let mut bad = args("wh3");
        bad.units_as_generals_base64 = Some("***".into());
        assert_eq!(build_entries(PackGame::Wh3, &bad).unwrap_err().code, crate::error::INVALID_ARGS);
    }

    #[test]
    fn header_and_compression_flag_per_game() {
        // (game, signature, compression flag in the index)
        let table = [
            ("wh3", "PFH5", true),
            ("wh2", "PFH5", true),
            ("threeKingdoms", "PFH5", true),
            ("attila", "PFH4", false),
            ("troy", "PFH5", true),
            ("pharaoh", "PFH5", true),
            ("dynasties", "PFH5", true),
            ("rome2", "PFH4", false),
            ("shogun2", "PFH3", false),
            ("thrones", "PFH4", false),
        ];
        for (game, signature, compression) in table {
            let mut one = args(game);
            one.flags.script_logging = true;
            let entries = build_entries(PackGame::from_id(game).unwrap(), &one).unwrap();
            let bytes = build_pack(PackGame::from_id(game).unwrap(), &entries).unwrap().unwrap();
            assert_eq!(&bytes[0..4], signature.as_bytes(), "{game}");
            assert_eq!(&bytes[4..8], 3i32.to_le_bytes());
            assert_eq!(&bytes[8..16], [0u8; 8]);
            assert_eq!(&bytes[16..20], 1i32.to_le_bytes());
            // index size is name + NUL + 4, plus the flag byte only for formats that have it
            let name = SCRIPT_LOGGING_ENTRY.len();
            assert_eq!(&bytes[20..24], ((name + 5 + usize::from(compression)) as i32).to_le_bytes(), "{game}");
            assert_eq!(&bytes[24..28], 0x7fff_ffffi32.to_le_bytes());
            let entry_len = 4 + usize::from(compression) + name + 1;
            assert_eq!(bytes.len(), 28 + entry_len + 1, "{game}");
            assert_eq!(&bytes[28..32], 1i32.to_le_bytes());
            if compression {
                assert_eq!(bytes[32], 0, "{game}");
            }
            assert_eq!(*bytes.last().unwrap(), 0);
        }
    }

    #[test]
    fn intro_movie_games() {
        for game in ["wh3", "threeKingdoms"] {
            let mut one = args(game);
            one.flags.skip_intro_movies = true;
            let entries = build_entries(PackGame::from_id(game).unwrap(), &one).unwrap();
            assert!(!entries.is_empty() && entries.iter().all(|(_, data)| data == EMPTY_MOVIE), "{game}");
        }
        assert_eq!(EMPTY_MOVIE.len(), 595);
        assert_eq!(&EMPTY_MOVIE[..4], b"CAMV");
    }

    #[test]
    fn entry_names_are_ascii_so_the_index_size_is_byte_exact() {
        // Every name is a constant today; a non-ASCII one would still be sized by its UTF-8 length (`name.len()`).
        let mut all = args("wh3");
        all.flags = OptionPackFlags { skip_intro_movies: true, script_logging: true, auto_start_custom_battle: false, auto_start_new_campaign: true };
        all.auto_start_scripts = Some(scripts());
        all.lua_socket_loader = Some("x".into());
        all.units_as_generals_base64 = Some(String::new());
        all.mixer_startpos_base64 = Some(String::new());
        for (name, _) in build_entries(PackGame::Wh3, &all).unwrap() {
            assert!(name.is_ascii(), "{name}");
        }
    }

    #[test]
    fn a_failed_open_carries_the_node_code() {
        let dir = temp_dir("err");
        let mut one = args("wh3");
        one.flags.script_logging = true;
        // missing folder
        let error = write(&dir.join("gone").join("!!!!out.pack"), "wh3", one.clone()).unwrap_err();
        assert_eq!(error.code, "ENOENT");
        // the target is a folder
        let folder = dir.join("!!!!out.pack");
        fs::create_dir(&folder).unwrap();
        let error = write(&folder, "wh3", one).unwrap_err();
        assert!(!error.code.is_empty() && error.code != "IO", "{error:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn writes_the_whole_pack_to_the_target_and_truncates_a_longer_old_one() {
        let dir = temp_dir("write");
        let target = dir.join("!!!!out.pack");
        fs::write(&target, vec![7u8; 5000]).unwrap();
        let mut one = args("wh3");
        one.flags.script_logging = true;
        assert_eq!(write(&target, "wh3", one).unwrap(), WriteOptionPackResult { written: true });
        let bytes = fs::read(&target).unwrap();
        assert_eq!(bytes.len(), 28 + 4 + 1 + SCRIPT_LOGGING_ENTRY.len() + 1 + 1);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }
}
