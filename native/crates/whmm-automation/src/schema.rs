//! One description of a request, used to validate it the way the zod schemas do (same issues, same order, defaults
//! applied, unknown keys rejected) and to write the MCP JSON Schema of `tools/list`.
use whmm_core::js::number_to_string;
use whmm_core::json::{Json, JsonObject};

use crate::value::Value;

const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

#[derive(Debug, Clone)]
pub enum Type {
    /// Lengths are UTF-16 code units, as in JavaScript.
    String {
        min: Option<usize>,
        max: Option<usize>,
    },
    Number,
    Integer {
        min: Option<i64>,
        max: Option<i64>,
    },
    Boolean,
    Null,
    Literal(&'static str),
    Enum(&'static [&'static str]),
    Array {
        item: Box<Type>,
        min: Option<usize>,
        max: Option<usize>,
    },
    Object(Box<Object>),
    Union(Vec<Type>),
    /// Objects told apart by the literal in `key`.
    Tagged {
        key: &'static str,
        options: Vec<(&'static str, Object)>,
    },
    /// An object with any values.
    Record,
    Nullable(Box<Type>),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: &'static str,
    pub ty: Type,
    pub optional: bool,
    pub default: Option<Json>,
    pub description: Option<&'static str>,
}

impl Field {
    pub fn new(name: &'static str, ty: Type) -> Self {
        Self {
            name,
            ty,
            optional: false,
            default: None,
            description: None,
        }
    }
    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }
    pub fn default(mut self, value: Json) -> Self {
        self.default = Some(value);
        self
    }
    pub fn describe(mut self, text: &'static str) -> Self {
        self.description = Some(text);
        self
    }
}

/// A `.refine()`: a check on the parsed object and its message.
pub type Refinement = (fn(&JsonObject) -> bool, &'static str);

/// A strict object.
#[derive(Debug, Clone)]
pub struct Object {
    pub fields: Vec<Field>,
    pub refinements: Vec<Refinement>,
}

impl Object {
    pub fn new(fields: Vec<Field>) -> Self {
        Self {
            fields,
            refinements: Vec::new(),
        }
    }
    pub fn refine(mut self, check: fn(&JsonObject) -> bool, message: &'static str) -> Self {
        self.refinements.push((check, message));
        self
    }
}

#[derive(Debug, Clone)]
pub enum Segment {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone)]
pub struct Issue {
    /// The keys before `path`, in zod's order.
    head: Vec<(&'static str, Value)>,
    path: Vec<Segment>,
    message: String,
    /// Later checks still run after this issue (zod's `continue`).
    continuable: bool,
}

impl Issue {
    fn new(head: Vec<(&'static str, Value)>, message: String, continuable: bool) -> Self {
        Self {
            head,
            path: Vec::new(),
            message,
            continuable,
        }
    }

    /// `path: message`, as the MCP SDK words an issue.
    pub fn text(&self) -> String {
        let path: Vec<String> = self
            .path
            .iter()
            .map(|segment| match segment {
                Segment::Key(key) => key.clone(),
                Segment::Index(index) => index.to_string(),
            })
            .collect();
        match path.is_empty() {
            true => self.message.clone(),
            false => format!("{}: {}", path.join("."), self.message),
        }
    }

    pub fn to_value(&self) -> Value {
        let mut entries: Vec<(String, Value)> = self
            .head
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        let path = self
            .path
            .iter()
            .map(|segment| match segment {
                Segment::Key(key) => Value::from(key),
                Segment::Index(index) => Value::from(*index),
            })
            .collect();
        entries.push(("path".to_string(), Value::Arr(path)));
        entries.push(("message".to_string(), Value::from(&self.message)));
        Value::Obj(entries)
    }
}

fn received(value: Option<&Json>) -> &'static str {
    match value {
        None => "undefined",
        Some(Json::Null) => "null",
        Some(Json::Bool(_)) => "boolean",
        Some(Json::Num(n)) if n.is_infinite() => "Infinity",
        Some(Json::Num(_)) => "number",
        Some(Json::Str(_)) => "string",
        Some(Json::Arr(_)) => "array",
        Some(Json::Obj(_)) => "object",
    }
}

fn invalid_type(expected: &str, value: Option<&Json>) -> Issue {
    let mut head = vec![
        ("expected", Value::from(expected)),
        ("code", Value::from("invalid_type")),
    ];
    let received = received(value);
    if expected == "number" && received == "Infinity" {
        head.push(("received", Value::from("Infinity")));
    }
    Issue::new(
        head,
        format!("Invalid input: expected {expected}, received {received}"),
        false,
    )
}

fn invalid_value(values: &[&str]) -> Issue {
    let listed: Vec<String> = values.iter().map(|v| format!("\"{v}\"")).collect();
    let message = match listed.as_slice() {
        [only] => format!("Invalid input: expected {only}"),
        _ => format!("Invalid option: expected one of {}", listed.join("|")),
    };
    Issue::new(
        vec![
            ("code", "invalid_value".into()),
            ("values", Value::strings(values)),
        ],
        message,
        false,
    )
}

/// `too_small` / `too_big` of a string, array or number.
fn size_issue(origin: &str, small: bool, limit: f64) -> Issue {
    let (code, key) = if small {
        ("too_small", "minimum")
    } else {
        ("too_big", "maximum")
    };
    let head = vec![
        ("origin", origin.into()),
        ("code", code.into()),
        (key, limit.into()),
        ("inclusive", true.into()),
    ];
    let limit = number_to_string(limit);
    let sign = if small { ">=" } else { "<=" };
    let size = if small { "Too small" } else { "Too big" };
    let message = match origin {
        "string" => format!("{size}: expected string to have {sign}{limit} characters"),
        "array" => format!("{size}: expected array to have {sign}{limit} items"),
        _ => format!("{size}: expected {origin} to be {sign}{limit}"),
    };
    Issue::new(head, message, true)
}

fn safe_integer_issue(small: bool) -> Issue {
    let (code, key, limit) = if small {
        ("too_small", "minimum", -MAX_SAFE_INTEGER)
    } else {
        ("too_big", "maximum", MAX_SAFE_INTEGER)
    };
    let head = vec![
        ("code", code.into()),
        (key, limit.into()),
        (
            "note",
            "Integers must be within the safe integer range.".into(),
        ),
        ("origin", "int".into()),
        ("inclusive", true.into()),
    ];
    let message = if small {
        format!(
            "Too small: expected int to be >={}",
            number_to_string(limit)
        )
    } else {
        format!("Too big: expected int to be <={}", number_to_string(limit))
    };
    Issue::new(head, message, true)
}

fn push_all(issues: &mut Vec<Issue>, segment: Segment, nested: Vec<Issue>) {
    for mut issue in nested {
        issue.path.insert(0, segment.clone());
        issues.push(issue);
    }
}

struct Parsed {
    value: Json,
    issues: Vec<Issue>,
}

impl Parsed {
    fn ok(value: Json) -> Self {
        Self {
            value,
            issues: Vec::new(),
        }
    }
    fn fail(issue: Issue) -> Self {
        Self {
            value: Json::Null,
            issues: vec![issue],
        }
    }
    fn aborted(&self) -> bool {
        self.issues.iter().any(|issue| !issue.continuable)
    }
}

/// A string or array check on a value of another type: zod still applies the length checks to whatever has a `length`.
fn wrong_type(
    expected: &str,
    value: Option<&Json>,
    min: Option<usize>,
    max: Option<usize>,
) -> Parsed {
    let mut parsed = Parsed::fail(invalid_type(expected, value));
    let length = match value {
        Some(Json::Str(text)) => Some(("string", text.encode_utf16().count() as f64)),
        Some(Json::Arr(items)) => Some(("array", items.len() as f64)),
        Some(Json::Obj(object)) => match object.get("length") {
            Some(Json::Num(length)) => Some(("unknown", *length)),
            _ => None,
        },
        _ => None,
    };
    if let Some((origin, length)) = length {
        if let Some(min) = min.filter(|min| length < *min as f64) {
            parsed.issues.push(size_issue(origin, true, min as f64));
        }
        if let Some(max) = max.filter(|max| length > *max as f64) {
            parsed.issues.push(size_issue(origin, false, max as f64));
        }
    }
    parsed
}

/// Validates `value` against a strict object: the parsed object with defaults applied, or the issues.
pub fn validate(schema: &Object, value: &Json) -> Result<JsonObject, Vec<Issue>> {
    let parsed = parse_object(schema, Some(value));
    match parsed.value {
        Json::Obj(object) if parsed.issues.is_empty() => Ok(object),
        _ => Err(parsed.issues),
    }
}

fn parse_object(schema: &Object, value: Option<&Json>) -> Parsed {
    let Some(Json::Obj(input)) = value else {
        return Parsed::fail(invalid_type("object", value));
    };
    let mut output = JsonObject::new();
    let mut issues = Vec::new();
    for field in &schema.fields {
        let given = input.get(field.name);
        if given.is_none() {
            if let Some(default) = &field.default {
                output.insert(field.name, default.clone());
                continue;
            }
            if field.optional {
                continue;
            }
        }
        let parsed = parse(&field.ty, given);
        push_all(
            &mut issues,
            Segment::Key(field.name.to_string()),
            parsed.issues,
        );
        output.insert(field.name, parsed.value);
    }
    let unknown: Vec<&String> = input
        .keys()
        .filter(|key| !schema.fields.iter().any(|f| f.name == key.as_str()))
        .collect();
    if !unknown.is_empty() {
        let listed = unknown
            .iter()
            .map(|key| format!("\"{key}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let plural = if unknown.len() > 1 { "s" } else { "" };
        issues.push(Issue::new(
            vec![
                ("code", "unrecognized_keys".into()),
                ("keys", Value::strings(&unknown)),
            ],
            format!("Unrecognized key{plural}: {listed}"),
            true,
        ));
    }
    if issues.iter().all(|issue| issue.continuable) {
        for (check, message) in &schema.refinements {
            if !check(&output) {
                issues.push(Issue::new(
                    vec![("code", "custom".into())],
                    message.to_string(),
                    true,
                ));
            }
        }
    }
    Parsed {
        value: Json::Obj(output),
        issues,
    }
}

fn parse(ty: &Type, value: Option<&Json>) -> Parsed {
    match ty {
        Type::String { min, max } => {
            let Some(Json::Str(text)) = value else {
                return wrong_type("string", value, *min, *max);
            };
            let mut issues = Vec::new();
            let length = text.encode_utf16().count();
            if let Some(min) = min.filter(|min| length < *min) {
                issues.push(size_issue("string", true, min as f64));
            }
            if let Some(max) = max.filter(|max| length > *max) {
                issues.push(size_issue("string", false, max as f64));
            }
            Parsed {
                value: Json::Str(text.clone()),
                issues,
            }
        }
        Type::Number => match value {
            Some(Json::Num(number)) if number.is_finite() => Parsed::ok(Json::Num(*number)),
            _ => Parsed::fail(invalid_type("number", value)),
        },
        Type::Integer { min, max } => {
            let Some(Json::Num(number)) = value else {
                return Parsed::fail(invalid_type("number", value));
            };
            let number = *number;
            if !number.is_finite() {
                return Parsed::fail(invalid_type("number", value));
            }
            if number.fract() != 0.0 {
                let mut issue = invalid_type("int", value);
                issue.head.insert(1, ("format", "safeint".into()));
                return Parsed::fail(issue);
            }
            let mut issues = Vec::new();
            if number.abs() > MAX_SAFE_INTEGER {
                issues.push(safe_integer_issue(number < 0.0));
            }
            if let Some(min) = min.filter(|min| number < *min as f64) {
                issues.push(size_issue("number", true, min as f64));
            }
            if let Some(max) = max.filter(|max| number > *max as f64) {
                issues.push(size_issue("number", false, max as f64));
            }
            Parsed {
                value: Json::Num(number),
                issues,
            }
        }
        Type::Boolean => match value {
            Some(Json::Bool(flag)) => Parsed::ok(Json::Bool(*flag)),
            _ => Parsed::fail(invalid_type("boolean", value)),
        },
        Type::Null => match value {
            Some(Json::Null) => Parsed::ok(Json::Null),
            _ => Parsed::fail(invalid_type("null", value)),
        },
        Type::Literal(expected) => match value {
            Some(Json::Str(text)) if text == expected => Parsed::ok(Json::Str(text.clone())),
            _ => Parsed::fail(invalid_value(&[expected])),
        },
        Type::Enum(options) => match value {
            Some(Json::Str(text)) if options.contains(&text.as_str()) => {
                Parsed::ok(Json::Str(text.clone()))
            }
            _ => Parsed::fail(invalid_value(options)),
        },
        Type::Array { item, min, max } => {
            let Some(Json::Arr(items)) = value else {
                return wrong_type("array", value, *min, *max);
            };
            let mut issues = Vec::new();
            let mut output = Vec::with_capacity(items.len());
            for (index, element) in items.iter().enumerate() {
                let parsed = parse(item, Some(element));
                push_all(&mut issues, Segment::Index(index), parsed.issues);
                output.push(parsed.value);
            }
            if let Some(min) = min.filter(|min| items.len() < *min) {
                issues.push(size_issue("array", true, min as f64));
            }
            if let Some(max) = max.filter(|max| items.len() > *max) {
                issues.push(size_issue("array", false, max as f64));
            }
            Parsed {
                value: Json::Arr(output),
                issues,
            }
        }
        Type::Object(object) => parse_object(object, value),
        Type::Union(options) => {
            let mut results = Vec::with_capacity(options.len());
            for option in options {
                let parsed = parse(option, value);
                if parsed.issues.is_empty() {
                    return parsed;
                }
                results.push(parsed);
            }
            let mut usable = results
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.aborted())
                .map(|(i, _)| i);
            if let (Some(index), None) = (usable.next(), usable.next()) {
                return results.swap_remove(index);
            }
            let errors = results
                .iter()
                .map(|r| Value::Arr(r.issues.iter().map(Issue::to_value).collect()))
                .collect::<Vec<_>>();
            Parsed::fail(Issue::new(
                vec![
                    ("code", "invalid_union".into()),
                    ("errors", Value::Arr(errors)),
                ],
                "Invalid input".to_string(),
                false,
            ))
        }
        Type::Tagged { key, options } => {
            let Some(Json::Obj(input)) = value else {
                let mut issue = invalid_type("object", value);
                issue.head.swap(0, 1);
                return Parsed::fail(issue);
            };
            let tag = input.get(key).and_then(Json::as_str);
            if let Some((_, object)) = options.iter().find(|(name, _)| Some(*name) == tag) {
                return parse_object(object, value);
            }
            let names: Vec<&str> = options.iter().map(|(name, _)| *name).collect();
            let listed = names
                .iter()
                .map(|n| format!("'{n}'"))
                .collect::<Vec<_>>()
                .join(" | ");
            let mut issue = Issue::new(
                vec![
                    ("code", "invalid_union".into()),
                    ("errors", Value::Arr(Vec::new())),
                    ("note", "No matching discriminator".into()),
                    ("discriminator", (*key).into()),
                    ("options", Value::strings(&names)),
                ],
                format!("Invalid discriminator value. Expected {listed}"),
                false,
            );
            issue.path.push(Segment::Key(key.to_string()));
            Parsed::fail(issue)
        }
        Type::Record => match value {
            Some(Json::Obj(object)) => Parsed::ok(Json::Obj(object.clone())),
            _ => Parsed::fail(invalid_type("record", value)),
        },
        Type::Nullable(inner) => match value {
            Some(Json::Null) => Parsed::ok(Json::Null),
            _ => parse(inner, value),
        },
    }
}

// ---- JSON Schema ------------------------------------------------------------------------------------------------

fn text(value: &str) -> Json {
    Json::Str(value.to_string())
}

fn list(values: &[&str]) -> Json {
    Json::Arr(values.iter().map(|v| text(v)).collect())
}

/// The `inputSchema` of an MCP tool: the request without its `operation`.
pub fn input_schema(schema: &Object) -> Json {
    let mut out = JsonObject::new();
    out.insert("type", text("object"));
    out.insert(
        "$schema",
        text("https://json-schema.org/draft/2020-12/schema"),
    );
    object_members(&mut out, schema, "operation");
    Json::Obj(out)
}

fn object_members(out: &mut JsonObject, schema: &Object, skip: &str) {
    let fields = || schema.fields.iter().filter(move |f| f.name != skip);
    let mut properties = JsonObject::new();
    for field in fields() {
        let mut property = JsonObject::new();
        if let Some(default) = &field.default {
            property.insert("default", default.clone());
        }
        if let Some(description) = field.description {
            property.insert("description", text(description));
        }
        type_members(&mut property, &field.ty);
        properties.insert(field.name, Json::Obj(property));
    }
    out.insert("properties", Json::Obj(properties));
    let required: Vec<Json> = fields()
        .filter(|f| !f.optional && f.default.is_none())
        .map(|f| text(f.name))
        .collect();
    if !required.is_empty() {
        out.insert("required", Json::Arr(required));
    }
    out.insert("additionalProperties", Json::Bool(false));
}

fn type_schema(ty: &Type) -> Json {
    let mut out = JsonObject::new();
    type_members(&mut out, ty);
    Json::Obj(out)
}

/// `{type: [..]}` when every option is only a type name, else `{anyOf: [..]}`.
fn any_of(out: &mut JsonObject, options: Vec<Json>) {
    let names: Vec<Json> = options
        .iter()
        .filter_map(|o| {
            o.as_obj()
                .filter(|o| o.len() == 1)
                .and_then(|o| o.get("type"))
                .cloned()
        })
        .collect();
    if names.len() == options.len() {
        out.insert("type", Json::Arr(names));
    } else {
        out.insert("anyOf", Json::Arr(options));
    }
}

fn type_members(out: &mut JsonObject, ty: &Type) {
    let insert_type = |out: &mut JsonObject, name: &str| {
        out.insert("type", text(name));
    };
    match ty {
        Type::String { min, max } => {
            insert_type(out, "string");
            if let Some(min) = min {
                out.insert("minLength", Json::Num(*min as f64));
            }
            if let Some(max) = max {
                out.insert("maxLength", Json::Num(*max as f64));
            }
        }
        Type::Number => insert_type(out, "number"),
        Type::Integer { min, max } => {
            insert_type(out, "integer");
            out.insert(
                "minimum",
                Json::Num(min.map_or(-MAX_SAFE_INTEGER, |v| v as f64)),
            );
            out.insert(
                "maximum",
                Json::Num(max.map_or(MAX_SAFE_INTEGER, |v| v as f64)),
            );
        }
        Type::Boolean => insert_type(out, "boolean"),
        Type::Null => insert_type(out, "null"),
        Type::Literal(value) => {
            insert_type(out, "string");
            out.insert("const", text(value));
        }
        Type::Enum(values) => {
            insert_type(out, "string");
            out.insert("enum", list(values));
        }
        Type::Array { item, min, max } => {
            if let Some(min) = min {
                out.insert("minItems", Json::Num(*min as f64));
            }
            if let Some(max) = max {
                out.insert("maxItems", Json::Num(*max as f64));
            }
            insert_type(out, "array");
            out.insert("items", type_schema(item));
        }
        Type::Object(object) => {
            insert_type(out, "object");
            object_members(out, object, "");
        }
        Type::Union(options) => any_of(out, options.iter().map(type_schema).collect()),
        Type::Tagged { options, .. } => {
            let options = options
                .iter()
                .map(|(_, o)| type_schema(&Type::Object(Box::new(o.clone()))))
                .collect();
            out.insert("oneOf", Json::Arr(options));
        }
        Type::Record => {
            insert_type(out, "object");
            out.insert(
                "propertyNames",
                type_schema(&Type::String {
                    min: None,
                    max: None,
                }),
            );
            out.insert("additionalProperties", Json::Obj(JsonObject::new()));
        }
        Type::Nullable(inner) => any_of(out, vec![type_schema(inner), type_schema(&Type::Null)]),
    }
}
