//! `whmm-cli`: the headless pack commands. A thin adapter over `whmm-automation`: arguments, readable text, exit codes
//! and progress on stderr.
#![deny(unsafe_code)]

mod args;
mod checklist;
mod inspect;
mod mcp;
mod progress;
mod request;
mod signals;

use std::io::{IsTerminal as _, Write as _};
use std::sync::Arc;

use args::Args;
use whmm_automation::app_client::AppHost;
use whmm_automation::cache::{
    default_cache_directory, validate_configured_paths, MemoryCache, DEFAULT_MEMORY_MIB,
};
use whmm_automation::discovery::{Host as _, SystemHost};
use whmm_automation::policy::{contains_path, FilesystemPolicy};
use whmm_automation::references::disk::DiskReferences;
use whmm_automation::registry::{execute, not_ported, success};
use whmm_automation::{AutomationError, CancelToken, Code, Context, Json, Result, Value};

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = include_str!("help.txt");

fn out(text: &str) {
    // A closed pipe is not an error.
    let _ = std::io::stdout().write_all(text.as_bytes());
}

fn err(text: &str) {
    let _ = std::io::stderr().write_all(text.as_bytes());
}

/// What `--cache-stats` needs after the command.
#[derive(Default)]
struct CacheState {
    requested: bool,
    cache: Option<Arc<MemoryCache>>,
}

impl CacheState {
    fn print(&self) {
        if !self.requested {
            return;
        }
        let snapshot = match &self.cache {
            Some(cache) => cache.stats(),
            None => MemoryCache::disabled_stats(),
        };
        err(&format!("[cache-stats] {}\n", snapshot.to_json()));
    }
}

fn check_input_sources(
    args: &Args,
    request: &whmm_automation::JsonObject,
    context: &Context,
) -> Result<()> {
    for source in ["input", "paths-from"]
        .iter()
        .filter_map(|flag| args.get(flag))
    {
        let input = context.policy.assert_read_path(source)?;
        let text = |key: &str| request.get(key).and_then(Json::as_str);
        if text("operation") == Some("pack_extract") {
            if let Some(output) = text("outputPath") {
                let root = context.policy.assert_write_path(output)?;
                if contains_path(&root, &input) {
                    return Err(AutomationError::new(
                        Code::Conflict,
                        "Extraction directory must not contain the CLI input file",
                    ));
                }
            }
        }
        for output in ["outputPath", "extractTo", "reportPath", "manifestPath"]
            .iter()
            .filter_map(|key| text(key))
        {
            context
                .policy
                .assert_output_distinct_from_sources(output, std::slice::from_ref(&input))?;
        }
    }
    Ok(())
}

fn run(arguments: &[String], cache: &mut CacheState, cancel: CancelToken) -> Result<i32> {
    let args = args::parse(arguments)?;
    let command = &args.positionals;
    let format = args.get("format").unwrap_or("text");
    cache.requested = args.has("cache-stats");
    if args.has("help") || command.is_empty() || command.iter().any(|c| c == "help") {
        let suffix = match command.is_empty() {
            true => String::new(),
            false => format!("\n\nCommand: {}", command.join(" ")),
        };
        out(&format!("{}{suffix}\n", HELP.replace("\r\n", "\n")));
        return Ok(0);
    }
    if command.len() == 2 && command[0] == "native" && command[1] == "status" {
        return Err(not_ported("native_status"));
    }
    if !matches!(format, "json" | "text" | "checklist") {
        return Err(AutomationError::invalid(format!(
            "Unsupported output format: {format}"
        )));
    }
    if args.has("progress") && args.has("no-progress") {
        return Err(AutomationError::invalid(
            "Use only one of --progress and --no-progress",
        ));
    }
    let progress_enabled =
        !args.has("no-progress") && (args.has("progress") || std::io::stderr().is_terminal());
    let memory = match args.get("cache-memory-mib") {
        _ if args.has("no-cache") => None,
        Some(value) => {
            let value = request::parse_number(value, "cache-memory-mib")?;
            if !(1.0..=1024.0).contains(&value) {
                return Err(AutomationError::invalid(
                    "--cache-memory-mib must be between 1 and 1024",
                ));
            }
            Some(value as u64)
        }
        None => Some(DEFAULT_MEMORY_MIB),
    };
    let policy = FilesystemPolicy::new(None, None, cancel);
    let mut context = Context::new(policy);
    context.app = Some(AppHost::current(&context));
    // One request per process: what scans read is not kept, so that the peak does not rise.
    if let Some(mib) = memory {
        let shared = Arc::new(MemoryCache::new(mib, false));
        context.set_cache(shared.clone());
        cache.cache = Some(shared);
    }
    if progress_enabled {
        context.progress = Some(progress::reporter());
    }
    if memory.is_some() {
        let explicit = args.get("cache-dir");
        let directory = match explicit {
            Some(directory) => directory.to_string(),
            None => {
                let env = |name: &str| context.env(name).map(str::to_string);
                default_cache_directory(env, &SystemHost(&context).home())
            }
        };
        let whmm_cache_dir = args.get("whmm-cache-dir");
        let mut directory = Some(directory.as_str());
        if let Err(error) = validate_configured_paths(&context.policy, directory, whmm_cache_dir) {
            if explicit.is_some() || error.code != Code::IoAccess {
                return Err(error);
            }
            err("[info] Default disk cache unavailable; using memory cache.\n");
            directory = None;
            validate_configured_paths(&context.policy, None, whmm_cache_dir)?;
        }
        context.disk = DiskReferences::new(directory, whmm_cache_dir);
    }
    let request = request::build(command, &args, &context)?;
    let text = |key: &str| request.get(key).and_then(Json::as_str);
    if format == "checklist"
        && (text("operation") != Some("pack_diff")
            || !request.get("affectedUnits").is_some_and(Json::is_truthy))
    {
        return Err(AutomationError::invalid(
            "--format checklist requires pack diff --affected-units",
        ));
    }
    check_input_sources(&args, &request, &context)?;
    let validating = text("operation") == Some("pack_validate");
    let outcome = execute(&context, &Json::Obj(request));
    if context.disk.take_unavailable() {
        err("[info] Headless cache persistence is unavailable under the configured write roots; using readable cache, memory, or source data.\n");
    }
    let outcome = outcome?;
    for item in &outcome.diagnostics {
        let part = |key: &str| match item.get(key) {
            Some(Value::Str(text)) => text.as_str(),
            _ => "",
        };
        let path = match part("path") {
            "" => String::new(),
            path => format!(" ({path})"),
        };
        err(&format!(
            "[{}] {}: {}{path}\n",
            part("severity"),
            part("code"),
            part("message")
        ));
    }
    let invalid_pack = validating && outcome.data.get("valid") == Some(&Value::Bool(false));
    match format {
        "json" => out(&format!("{}\n", success(outcome).to_json())),
        "checklist" => out(&checklist::format(&outcome.data)),
        _ => out(&format!(
            "{}\n",
            inspect::inspect(&outcome.data, std::io::stdout().is_terminal())
        )),
    }
    Ok(if invalid_pack { 5 } else { 0 })
}

fn main() {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // The server has its own arguments, output and shutdown.
    if arguments.first().is_some_and(|first| first == "mcp") {
        std::process::exit(mcp::run(&arguments[1..]));
    }
    let cancel = CancelToken::default();
    signals::install(cancel.clone());
    let mut cache = CacheState::default();
    let code = run(&arguments, &mut cache, cancel).unwrap_or_else(|error| {
        out(&format!("{}\n", error.to_response().to_json()));
        err(&format!("{error}\n"));
        error.code.exit_code()
    });
    cache.print();
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}
