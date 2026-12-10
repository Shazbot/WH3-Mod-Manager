//! Cache keys of optimized Workshop packs (S20-1a), a byte-exact port of `cacheKey.ts`.
//!
//! A key is `sha256(JSON.stringify(parts))` truncated to 32 hex characters. The exact key covers every enabled mod;
//! the narrow key only the consumers the host found relevant. Existing cache entries must keep their keys, so the
//! hashed text is built with [`whmm_core::json::Json`] (insertion-ordered objects, `Number#toString` numbers) and
//! `JSON.stringify`'s string escaping.
//!
//! Inputs that can hold arbitrary Windows file names (the source name and the consumer paths) arrive as UTF-16 code
//! units. A lone surrogate cannot be turned into a Rust `String` without loss, and the key must not silently differ
//! from the one TypeScript computed, so such an input yields `None` (D-LONE-SURROGATE: that mod is not optimized).
//!
//! Edge notes (see the tests):
//! - `Math.round` rounds halves toward +infinity (`Math.round(-2.5) === -2`); `f64::round` rounds them away from
//!   zero (`-3`). They agree for every value >= 0 and for every non-half value. [`js_round`] reproduces JS exactly
//!   (mtimes are positive, so a negative half cannot occur in practice).
//! - `String#toLowerCase` and `str::to_lowercase` both apply the final sigma rule and map `U+0130` to `i` plus a
//!   combining dot; the fixture rows that contain sigma, sharp s and `U+0130` agree.
//! - The option names are sorted in plain byte order. `localeCompare` gives the same order for the 20 real option
//!   names (S20-0 pinned this), which are all lower camel case.

use whmm_core::json::{Json, JsonObject};
use whmm_core::js::lower;
use whmm_core::sha256::sha256_hex;

/// One optimizer option as the cache key sees it (`boolean | string`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OptionValue {
    Bool(bool),
    Text(String),
}

impl OptionValue {
    fn to_json(&self) -> Json {
        match self {
            OptionValue::Bool(value) => Json::Bool(*value),
            OptionValue::Text(value) => Json::Str(value.clone()),
        }
    }
}

/// `OptimizerKeyBase`. Numbers are JS numbers (`f64`); `mtime_ms` is the unrounded `Stats.mtimeMs`.
#[derive(Clone, Debug)]
pub(crate) struct KeyBase {
    pub profile: String,
    /// In any order; the key sorts them by name.
    pub options: Vec<(String, OptionValue)>,
    /// UTF-16 code units of the source pack's file name.
    pub source_name: Vec<u16>,
    pub source_size: f64,
    pub source_mtime_ms: f64,
    pub output_version: f64,
    pub scan_version: f64,
    pub game_identity: String,
    pub schema_digest: String,
}

/// `KeyedConsumer`: a pack loaded with the mod, `before_source` when it loads before it.
#[derive(Clone, Debug)]
pub(crate) struct KeyedConsumer {
    /// UTF-16 code units of the load-order path exactly as given (never canonicalized).
    pub path: Vec<u16>,
    pub size: f64,
    pub mtime_ms: f64,
    pub before_source: bool,
}

/// `Math.round`: halves go toward +infinity; keeps the sign of zero out of the picture (`-0` prints as `0`).
pub(crate) fn js_round(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    // `value - floor(value)` is exact for every double, and 0.49999999999999994 stays below one half.
    let floor = value.floor();
    if value - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `path.replace(/\//g, "\\").toLowerCase()`.
fn comparable_path(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

fn decode(units: &[u16]) -> Option<String> {
    String::from_utf16(units).ok()
}

fn number(value: f64) -> Json {
    Json::Num(value)
}

fn base_parts(base: &KeyBase) -> Option<Vec<(&'static str, Json)>> {
    let mut options: Vec<&(String, OptionValue)> = base.options.iter().collect();
    options.sort_by(|first, second| first.0.as_bytes().cmp(second.0.as_bytes()));
    let mut option_object = JsonObject::new();
    for (name, value) in options {
        option_object.insert(name.clone(), value.to_json());
    }
    let mut source = JsonObject::new();
    source.insert("name", Json::Str(lower(&decode(&base.source_name)?)));
    source.insert("size", number(base.source_size));
    source.insert("mtimeMs", number(js_round(base.source_mtime_ms)));
    Some(vec![
        ("profile", Json::Str(base.profile.clone())),
        ("options", Json::Obj(option_object)),
        ("source", Json::Obj(source)),
        ("output", number(base.output_version)),
        ("game", Json::Str(base.game_identity.clone())),
        ("schema", Json::Str(base.schema_digest.clone())),
    ])
}

fn consumer_rows(consumers: &[KeyedConsumer]) -> Option<Json> {
    let mut rows = Vec::with_capacity(consumers.len());
    for consumer in consumers {
        rows.push(Json::Arr(vec![
            Json::Str(comparable_path(&decode(&consumer.path)?)),
            number(consumer.size),
            number(js_round(consumer.mtime_ms)),
            Json::Bool(consumer.before_source),
        ]));
    }
    Some(Json::Arr(rows))
}

/// The text the exact key hashes, `None` when a name or path holds a lone surrogate.
pub(crate) fn exact_key_text(base: &KeyBase, consumers: &[KeyedConsumer]) -> Option<String> {
    let mut object = JsonObject::new();
    object.insert("kind", Json::from("exact"));
    for (name, value) in base_parts(base)? {
        object.insert(name, value);
    }
    object.insert("scan", number(base.scan_version));
    object.insert("consumers", consumer_rows(consumers)?);
    Some(Json::Obj(object).to_json_string())
}

/// The text the narrow key hashes (no `scan`), `None` when a name or path holds a lone surrogate.
pub(crate) fn narrow_key_text(base: &KeyBase, relevant: &[KeyedConsumer]) -> Option<String> {
    let mut object = JsonObject::new();
    object.insert("kind", Json::from("narrow"));
    for (name, value) in base_parts(base)? {
        object.insert(name, value);
    }
    object.insert("consumers", consumer_rows(relevant)?);
    Some(Json::Obj(object).to_json_string())
}

fn hash(text: &str) -> String {
    sha256_hex(text.as_bytes())[..32].to_string()
}

/// Every enabled mod in load order, with its position relative to the optimized mod.
pub(crate) fn build_exact_key(base: &KeyBase, consumers: &[KeyedConsumer]) -> Option<String> {
    exact_key_text(base, consumers).map(|text| hash(&text))
}

/// Only the relevant consumers, in load order, with whether each loads before the mod.
pub(crate) fn build_narrow_key(base: &KeyBase, relevant: &[KeyedConsumer]) -> Option<String> {
    narrow_key_text(base, relevant).map(|text| hash(&text))
}
