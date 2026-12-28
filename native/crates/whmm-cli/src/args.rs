//! The command line, parsed as `util.parseArgs({ strict: true, allowPositionals: true })` parses it, with its messages.
use std::collections::HashMap;

use whmm_automation::{AutomationError, Result, Value};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Flag,
    Text,
}

const TEXT_OPTIONS: &str = "format input paths-from output folder loose-file table-format language mip surface report \
offset limit path-prefix glob file-glob query search-by match unit root-glob max-depth max-nodes max-edges max-roots \
max-work-nodes max-work-edges max-scan-sources max-index-edges max-results baseline semantic-offset semantic-limit \
include closure mode game-data extract-to pack-type cache-dir whmm-cache-dir cache-memory-mib preset only enable \
disable order save campaign-load-timeout game launch-timeout stop-timeout start-timeout app-path low-detail-exclude";
const FLAG_OPTIONS: &str = "keys-first texture-slots-only overwrite case-sensitive regex no-content effective \
affected-units full-payloads verify-sha256 details no-moves strict no-strict with-vanilla include-vanilla no-cache \
cache-stats progress no-progress dry-run enabled-only temporary continue skip-intros script-logging optimize-game native-logging low-detail-assets no-low-detail-mods low-detail-data-mods lua-socket \
time-campaign-load auto-start-battle auto-start-campaign restart no-start-app help";

fn kind(name: &str, texts: &str, flags: &str) -> Option<Kind> {
    if texts.split_whitespace().any(|option| option == name) {
        Some(Kind::Text)
    } else if flags.split_whitespace().any(|option| option == name) {
        Some(Kind::Flag)
    } else {
        None
    }
}

#[derive(Default, Debug)]
pub struct Args {
    pub positionals: Vec<String>,
    values: HashMap<String, Vec<String>>,
}

impl Args {
    pub fn has(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }
    /// The last value of an option.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values
            .get(name)
            .and_then(|values| values.last())
            .map(String::as_str)
    }
    /// Every value of a repeatable option.
    pub fn all(&self, name: &str) -> Option<&[String]> {
        self.values.get(name).map(Vec::as_slice)
    }
}

pub fn parse(arguments: &[String]) -> Result<Args> {
    parse_with(arguments, TEXT_OPTIONS, FLAG_OPTIONS)
}

/// The same for a program with its own options: `texts` take a value, `flags` do not.
pub fn parse_with(arguments: &[String], texts: &str, flags: &str) -> Result<Args> {
    let mut args = Args::default();
    let mut rest = arguments.iter();
    while let Some(argument) = rest.next() {
        if argument == "--" {
            args.positionals.extend(rest.cloned());
            break;
        }
        if argument.len() < 2 || !argument.starts_with('-') {
            args.positionals.push(argument.clone());
            continue;
        }
        let Some(long) = argument.strip_prefix("--") else {
            // There are no short options, so the first letter is the unknown one.
            let letter: String = argument.chars().skip(1).take(1).collect();
            return Err(unknown(&format!("-{letter}")));
        };
        let (name, inline) = match long.char_indices().skip(1).find(|(_, c)| *c == '=') {
            Some((at, _)) => (&long[..at], Some(long[at + 1..].to_string())),
            None => (long, None),
        };
        let raw = format!("--{name}");
        let Some(kind) = kind(name, texts, flags) else {
            return Err(unknown(&raw));
        };
        let value = match kind {
            Kind::Flag => {
                if inline.is_some() {
                    return Err(AutomationError::invalid(format!(
                        "Option '{raw}' does not take an argument"
                    )));
                }
                String::new()
            }
            Kind::Text => match inline {
                Some(value) => value,
                None => {
                    let Some(value) = rest.next() else {
                        return Err(AutomationError::invalid(format!(
                            "Option '{raw} <value>' argument missing"
                        )));
                    };
                    if value.len() > 1 && value.starts_with('-') {
                        return Err(AutomationError::invalid(format!(
                            "Option '{raw}' argument is ambiguous.\nDid you forget to specify the option argument for '{raw}'?\nTo specify an option argument starting with a dash use '{raw}=-XYZ'."
                        )));
                    }
                    value.clone()
                }
            },
        };
        args.values.entry(name.to_string()).or_default().push(value);
    }
    Ok(args)
}

fn unknown(raw: &str) -> AutomationError {
    AutomationError::invalid(format!(
        "Unknown option '{raw}'. To specify a positional argument starting with a '-', place it at the end of the command after '--', as in '-- {}",
        Value::from(raw).to_json()
    ))
}
