//! The structural half of `validateNativePatchStructure` (ajv, draft 2020-12, `allErrors: false`) over the three schema
//! files `src/nativePatches/schema-v{1,2,3}.json`, which are included, not copied. Only the keywords those files use are
//! implemented, in ajv's evaluation order (untyped `const`/`enum`/`oneOf`, then number, string, array and object keywords),
//! with ajv's messages; `oneOf` evaluates every branch and keeps the errors of the failing ones, and the text lists the
//! first eight errors as `errorsText` does.
use std::collections::HashMap;

use crate::json::Json;
use crate::json::JsonObject;
use regress::Regex;

const V1: &str = include_str!("../../../../../../src/nativePatches/schema-v1.json");
const V2: &str = include_str!("../../../../../../src/nativePatches/schema-v2.json");
const V3: &str = include_str!("../../../../../../src/nativePatches/schema-v3.json");

struct Validator<'a> {
    root: &'a Json,
    errors: Vec<(String, String)>,
    patterns: HashMap<String, Option<Regex>>,
}

fn escape_pointer(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

fn number_text(value: &Json) -> String {
    value.to_js_string()
}

fn type_matches(kind: &str, data: &Json) -> bool {
    match kind {
        "object" => matches!(data, Json::Obj(_)),
        "array" => matches!(data, Json::Arr(_)),
        "string" => matches!(data, Json::Str(_)),
        "boolean" => matches!(data, Json::Bool(_)),
        "null" => matches!(data, Json::Null),
        "number" => matches!(data, Json::Num(number) if number.is_finite()),
        "integer" => matches!(data, Json::Num(number) if number.is_finite() && number.fract() == 0.0),
        _ => true,
    }
}

impl Validator<'_> {
    fn push(&mut self, path: &str, message: impl Into<String>) {
        self.errors.push((path.to_string(), message.into()));
    }

    fn resolve(&self, reference: &str) -> Option<&Json> {
        let mut node = self.root;
        for part in reference.strip_prefix("#/")?.split('/') {
            node = node.get(part)?;
        }
        Some(node)
    }

    fn pattern_matches(&mut self, pattern: &str, text: &str) -> bool {
        let regex = self.patterns.entry(pattern.to_string()).or_insert_with(|| Regex::with_flags(pattern, "u").ok());
        regex.as_ref().is_some_and(|regex| regex.find(text).is_some())
    }

    /// Returns whether `data` is valid; errors are appended in ajv's order.
    fn validate(&mut self, schema: &Json, data: &Json, path: &str) -> bool {
        let Json::Obj(keywords) = schema else { return true };
        if let Some(Json::Str(reference)) = keywords.get("$ref") {
            return match self.resolve(reference).cloned() {
                Some(target) => self.validate(&target, data, path),
                None => true,
            };
        }
        let start = self.errors.len();
        // The type check reports first and ends the schema's evaluation.
        if let Some(kind) = keywords.get("type") {
            let kinds: Vec<String> = match kind {
                Json::Str(text) => vec![text.clone()],
                Json::Arr(items) => items.iter().map(Json::to_js_string).collect(),
                _ => Vec::new(),
            };
            if !kinds.is_empty() && !kinds.iter().any(|kind| type_matches(kind, data)) {
                self.push(path, format!("must be {}", kinds.join(",")));
                return false;
            }
        }
        if let Some(constant) = keywords.get("const") {
            if constant != data {
                self.push(path, "must be equal to constant");
            }
        }
        if let Some(Json::Arr(allowed)) = keywords.get("enum") {
            if !allowed.iter().any(|candidate| candidate == data) {
                self.push(path, "must be equal to one of the allowed values");
            }
        }
        if let Some(Json::Arr(branches)) = keywords.get("oneOf") {
            let before = self.errors.len();
            let mut passing = 0;
            for branch in branches {
                if self.validate(branch, data, path) {
                    passing += 1;
                }
            }
            if passing == 1 {
                self.errors.truncate(before);
            } else {
                self.push(path, "must match exactly one schema in oneOf");
            }
        }
        if self.errors.len() > start {
            return false;
        }
        if let Json::Num(number) = data {
            if let Some(Json::Num(limit)) = keywords.get("maximum") {
                if number > limit {
                    self.push(path, format!("must be <= {}", number_text(&Json::Num(*limit))));
                }
            }
            if let Some(Json::Num(limit)) = keywords.get("minimum") {
                if number < limit {
                    self.push(path, format!("must be >= {}", number_text(&Json::Num(*limit))));
                }
            }
            if self.errors.len() > start {
                return false;
            }
        }
        if let Json::Str(text) = data {
            if let Some(Json::Num(limit)) = keywords.get("minLength") {
                if (text.chars().count() as f64) < *limit {
                    self.push(path, format!("must NOT have fewer than {} characters", number_text(&Json::Num(*limit))));
                }
            }
            if self.errors.len() == start {
                if let Some(Json::Str(pattern)) = keywords.get("pattern") {
                    if !self.pattern_matches(pattern, text) {
                        self.push(path, format!("must match pattern \"{pattern}\""));
                    }
                }
            }
            if self.errors.len() > start {
                return false;
            }
        }
        if let Json::Arr(items) = data {
            if let Some(Json::Num(limit)) = keywords.get("maxItems") {
                if (items.len() as f64) > *limit {
                    self.push(path, format!("must NOT have more than {} items", number_text(&Json::Num(*limit))));
                }
            }
            if self.errors.len() == start {
                if let Some(Json::Num(limit)) = keywords.get("minItems") {
                    if (items.len() as f64) < *limit {
                        self.push(path, format!("must NOT have fewer than {} items", number_text(&Json::Num(*limit))));
                    }
                }
            }
            if self.errors.len() == start && keywords.get("uniqueItems") == Some(&Json::Bool(true)) {
                'search: for i in (1..items.len()).rev() {
                    for j in (0..i).rev() {
                        if items[i] == items[j] {
                            self.push(path, format!("must NOT have duplicate items (items ## {i} and {j} are identical)"));
                            break 'search;
                        }
                    }
                }
            }
            if self.errors.len() == start {
                if let Some(item_schema) = keywords.get("items") {
                    for (index, item) in items.iter().enumerate() {
                        if !self.validate(item_schema, item, &format!("{path}/{index}")) {
                            break;
                        }
                    }
                }
            }
            if self.errors.len() > start {
                return false;
            }
        }
        if let Json::Obj(object) = data {
            if let Some(Json::Arr(required)) = keywords.get("required") {
                for name in required {
                    let name = name.to_js_string();
                    if !object.contains_key(&name) {
                        self.push(path, format!("must have required property '{name}'"));
                        break;
                    }
                }
            }
            if self.errors.len() == start {
                if let Some(names) = keywords.get("propertyNames") {
                    for key in object.keys() {
                        if !self.validate(names, &Json::Str(key.clone()), path) {
                            self.push(path, "property name must be valid");
                            break;
                        }
                    }
                }
            }
            let properties: Option<&JsonObject> = keywords.get("properties").and_then(Json::as_obj);
            if self.errors.len() == start {
                match keywords.get("additionalProperties") {
                    Some(Json::Bool(false)) => {
                        if object.keys().any(|key| !properties.is_some_and(|properties| properties.contains_key(key))) {
                            self.push(path, "must NOT have additional properties");
                        }
                    }
                    Some(extra @ Json::Obj(_)) => {
                        for (key, value) in object.iter() {
                            if properties.is_some_and(|properties| properties.contains_key(key)) {
                                continue;
                            }
                            if !self.validate(extra, value, &format!("{path}/{}", escape_pointer(key))) {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if self.errors.len() == start {
                if let Some(properties) = properties {
                    for (name, sub) in properties.iter() {
                        if let Some(value) = object.get(name) {
                            if !self.validate(sub, value, &format!("{path}/{}", escape_pointer(name))) {
                                break;
                            }
                        }
                    }
                }
            }
        }
        self.errors.len() == start
    }
}

/// `validateNativePatchStructure(value, version)`.
pub fn validate(value: &Json, version: u8) -> Result<(), String> {
    let source = match version {
        1 => V1,
        2 => V2,
        _ => V3,
    };
    let schema = Json::parse(source).map_err(|error| error.to_string())?;
    let mut validator = Validator { root: &schema, errors: Vec::new(), patterns: HashMap::new() };
    if validator.validate(&schema, value, "") {
        return Ok(());
    }
    let text: Vec<String> = validator.errors.iter().take(8).map(|(path, message)| format!("manifest{path} {message}")).collect();
    Err(format!("Native patch schema validation failed: {}", text.join("; ")))
}
