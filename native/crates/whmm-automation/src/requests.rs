//! The requests of all 31 operations (`operationSchemas`), in the field order of the zod objects.
use std::sync::OnceLock;

use whmm_core::json::{Json, JsonObject};

use crate::schema::{Field, Object, Type};

fn f(name: &'static str, ty: Type) -> Field {
    Field::new(name, ty)
}

fn any_string() -> Type {
    Type::String {
        min: None,
        max: None,
    }
}
/// `z.string().min(1)`.
fn name() -> Type {
    Type::String {
        min: Some(1),
        max: None,
    }
}
fn sized(max: usize) -> Type {
    Type::String {
        min: Some(1),
        max: Some(max),
    }
}
fn int(min: i64, max: i64) -> Type {
    Type::Integer {
        min: Some(min),
        max: Some(max),
    }
}
fn at_least(min: i64) -> Type {
    Type::Integer {
        min: Some(min),
        max: None,
    }
}
fn array(item: Type, max: usize) -> Type {
    Type::Array {
        item: Box::new(item),
        min: None,
        max: Some(max),
    }
}
fn non_empty(item: Type, max: usize) -> Type {
    Type::Array {
        item: Box::new(item),
        min: Some(1),
        max: Some(max),
    }
}
fn object(fields: Vec<Field>) -> Type {
    Type::Object(Box::new(Object::new(fields)))
}
fn number(value: i64) -> Json {
    Json::Num(value as f64)
}
fn empty() -> Json {
    Json::Arr(Vec::new())
}
fn flag(name: &'static str, default: bool) -> Field {
    f(name, Type::Boolean).default(Json::Bool(default))
}
/// An integer field with bounds and a default.
fn bounded(name: &'static str, min: i64, max: i64, default: i64) -> Field {
    f(name, int(min, max)).default(number(default))
}
fn optional_name(field: &'static str) -> Field {
    f(field, name()).optional()
}
fn one_of(name: &'static str, values: &'static [&'static str], default: &str) -> Field {
    f(name, Type::Enum(values)).default(Json::Str(default.to_string()))
}
fn offset() -> Field {
    f("offset", at_least(0)).default(number(0))
}
fn limit() -> Field {
    bounded("limit", 1, 1000, 100)
}
fn report() -> Field {
    optional_name("reportPath")
}
fn page() -> [Field; 3] {
    [offset(), limit(), report()]
}

fn vanilla() -> [Field; 3] {
    [
        f("vanillaPackPaths", array(name(), 512)).optional(),
        optional_name("gameDataPath")
            .describe("WH3 data directory containing manifest.txt; overrides automatic discovery."),
        flag("withVanilla", false).describe(
            "Include base game manifest packs. Discover data via explicit paths, WHMM settings (including Windows settings under WSL), or Steam libraries. Mods retain priority.",
        ),
    ]
}

/// A scalar or an array of scalars.
fn filter_value() -> Type {
    let scalars = || vec![any_string(), Type::Number, Type::Boolean, Type::Null];
    let mut options = scalars();
    options.push(Type::Array {
        item: Box::new(Type::Union(scalars())),
        min: None,
        max: None,
    });
    Type::Union(options)
}
fn filter() -> Type {
    object(vec![
        f("field", name()),
        f(
            "op",
            Type::Enum(&["eq", "ne", "lt", "lte", "gt", "gte", "in", "contains"]),
        ),
        f("value", filter_value()),
    ])
}
fn row_root() -> Type {
    object(vec![
        f("filePath", name()),
        f("where", array(filter(), 1000)),
    ])
}

fn count(value: &JsonObject, key: &str) -> usize {
    value.get(key).and_then(Json::as_arr).map_or(0, Vec::len)
}
fn truthy(value: &JsonObject, key: &str) -> bool {
    value.get(key).is_some_and(Json::is_truthy)
}

/// Exactly one of `sourcePath` or `text`.
fn one_source(value: &JsonObject) -> bool {
    value.contains_key("sourcePath") != value.contains_key("text")
}
fn source_fields() -> Vec<Field> {
    vec![
        f("path", name()),
        optional_name("sourcePath"),
        f("text", any_string()).optional(),
    ]
}
fn file_change() -> Type {
    let with_source = |op: &'static str, message: &'static str| {
        let mut fields = vec![f("op", Type::Literal(op))];
        fields.extend(source_fields());
        (op, Object::new(fields).refine(one_source, message))
    };
    Type::Tagged {
        key: "op",
        options: vec![
            with_source("add", "add requires exactly one of sourcePath or text"),
            with_source(
                "replace",
                "replace requires exactly one of sourcePath or text",
            ),
            (
                "remove",
                Object::new(vec![f("op", Type::Literal("remove")), f("path", name())]),
            ),
        ],
    }
}
fn patch() -> Type {
    let wheres = || f("where", array(filter(), 1000));
    Type::Tagged {
        key: "op",
        options: vec![
            (
                "insert",
                Object::new(vec![
                    f("op", Type::Literal("insert")),
                    f("row", Type::Record),
                ]),
            ),
            (
                "update",
                Object::new(vec![
                    f("op", Type::Literal("update")),
                    wheres(),
                    f("set", Type::Record),
                ]),
            ),
            (
                "delete",
                Object::new(vec![f("op", Type::Literal("delete")), wheres()]),
            ),
        ],
    }
}

fn app_inputs() -> [Field; 3] {
    [
        flag("startApp", true),
        bounded("startTimeoutSeconds", 1, 600, 60),
        optional_name("appPath"),
    ]
}
fn selection_inputs() -> Vec<Field> {
    let mut fields = vec![optional_name("preset")];
    for key in ["only", "enable", "disable", "order"] {
        fields.push(f(key, array(name(), 5000)).optional());
    }
    fields
}

fn lookup_inputs() -> Vec<Field> {
    let mut fields = vec![f("packPaths", non_empty(name(), 512))];
    fields.extend(vanilla());
    fields.extend([
        f("query", sized(2048)),
        one_of("match", &["exact", "contains"], "exact"),
        flag("caseSensitive", false),
    ]);
    fields.extend(page());
    fields
}

/// `{ ...shape, key: ... }`: a later definition of a key keeps the first position.
fn replace(fields: &mut Vec<Field>, field: Field) {
    match fields.iter_mut().find(|f| f.name == field.name) {
        Some(slot) => *slot = field,
        None => fields.push(field),
    }
}

fn operation(op: &'static str, groups: Vec<Vec<Field>>) -> (&'static str, Object) {
    let mut fields = vec![f("operation", Type::Literal(op))];
    fields.extend(groups.into_iter().flatten());
    (op, Object::new(fields))
}

fn build() -> Vec<(&'static str, Object)> {
    let pack = || f("packPath", name());
    let pack_file = || vec![f("packPath", name()), f("filePath", name())];
    let output = || f("outputPath", name());
    let overwrite = || flag("overwrite", false);
    let packs = || f("packPaths", non_empty(name(), 512));
    let optional_packs = || f("packPaths", array(name(), 512)).default(empty());
    let sort = object(vec![
        f("field", name()),
        f("direction", Type::Enum(&["asc", "desc"])),
    ]);

    let extract = {
        let (op, schema) = operation(
            "pack_extract",
            vec![vec![
                optional_packs(),
                flag("withVanilla", false),
                optional_name("gameDataPath"),
                one_of(
                    "language",
                    &[
                        "br", "cn", "cz", "en", "fr", "ge", "it", "kr", "pl", "ru", "sp", "tr",
                        "zh",
                    ],
                    "en",
                ),
                f("folders", array(name(), 512)).default(empty()),
                f("looseFiles", array(name(), 10000)).default(empty()),
                output(),
                one_of("tableFormat", &["tsv", "raw"], "tsv"),
                flag("keysFirst", false),
                overwrite(),
                report(),
            ]],
        );
        let schema = schema
            .refine(
                |r| {
                    count(r, "packPaths") > 0
                        || truthy(r, "withVanilla")
                        || r.contains_key("gameDataPath")
                },
                "Provide packPaths or enable vanilla extraction",
            )
            .refine(
                |r| {
                    count(r, "looseFiles") == 0
                        || truthy(r, "withVanilla")
                        || r.contains_key("gameDataPath")
                },
                "looseFiles requires vanilla game data",
            )
            .refine(
                |r| {
                    !truthy(r, "keysFirst")
                        || r.get("tableFormat").and_then(Json::as_str) == Some("tsv")
                },
                "keysFirst requires TSV export",
            );
        (op, schema)
    };

    let subset = {
        let (op, schema) = operation(
            "pack_subset",
            vec![
                vec![
                    f("sourcePackPaths", non_empty(name(), 512)),
                    f("packPaths", non_empty(name(), 512)).optional(),
                ],
                vanilla().into(),
                vec![
                    f("paths", array(name(), 10000)).default(empty()),
                    f("prefixes", array(name(), 1000)).default(empty()),
                    f("globs", array(name(), 1000)).default(empty()),
                    f("tableNames", array(name(), 1000)).default(empty()),
                    f("assetRoots", array(name(), 1000)).default(empty()),
                    f("rows", array(row_root(), 1000)).default(empty()),
                    one_of("closure", &["none", "direct", "transitive"], "none"),
                    one_of("mode", &["external", "selfContained"], "external"),
                    flag("includeVanilla", false),
                    flag("strict", false),
                    offset(),
                    limit(),
                    output(),
                    overwrite(),
                    optional_name("manifestPath"),
                    report(),
                ],
            ],
        );
        let schema = schema.refine(
            |r| {
                [
                    "paths",
                    "prefixes",
                    "globs",
                    "tableNames",
                    "assetRoots",
                    "rows",
                ]
                .iter()
                .any(|k| count(r, k) > 0)
            },
            "At least one subset selection is required",
        );
        (op, schema)
    };

    let materials = {
        let (op, schema) = operation(
            "asset_materials",
            vec![
                vec![packs()],
                vanilla().into(),
                vec![
                    f("assetPaths", non_empty(name(), 1000)).optional(),
                    optional_name("unitKey"),
                    bounded("maxDepth", 0, 32, 32),
                    bounded("maxNodes", 1, 10000, 10000),
                    bounded("maxEdges", 1, 50000, 50000),
                    bounded("maxBindings", 1, 50000, 10000),
                ],
                page().into(),
            ],
        );
        let schema = schema.refine(
            |r| (count(r, "assetPaths") > 0) != r.contains_key("unitKey"),
            "asset materials requires exactly one of assetPaths or unitKey",
        );
        (op, schema)
    };

    let texture_edit = object(vec![
        f(
            "type",
            Type::Union(vec![sized(128), int(-0x8000_0000, 0x7fff_ffff)]),
        ),
        f("path", Type::Nullable(Box::new(any_string()))),
    ]);
    let rigid_edit = Type::Object(Box::new(
        Object::new(vec![
            f("lodIndex", at_least(0)).optional(),
            f("partIndex", at_least(0)).optional(),
            f("textures", non_empty(texture_edit, 1000)).optional(),
            f(
                "materialType",
                Type::Union(vec![sized(128), int(0, 0xffff)]),
            )
            .optional(),
            f("alphaMode", Type::Enum(&["opaque", "transparent"])).optional(),
        ])
        .refine(
            |e| {
                e.contains_key("textures")
                    || e.contains_key("materialType")
                    || e.contains_key("alphaMode")
            },
            "each rigid edit must change textures, materialType, or alphaMode",
        ),
    ));

    let launch_options = object(
        [
            "skipIntroMovies",
            "scriptLogging",
            "optimizeGame",
            "nativeLogging",
            "lowDetailAssets",
            "lowDetailModAssets",
            "lowDetailSkipDataMods",
            "luaSocket",
            "timeCampaignLoad",
            "autoStartCustomBattle",
            "autoStartNewCampaign",
            "makeUnitsGenerals",
            "closeAppOnPlay",
        ]
        .into_iter()
        .map(|key| f(key, Type::Boolean).optional())
        .chain([f("lowDetailExcludedMods", array(name(), 5000)).optional()])
        .collect(),
    );

    let unit_resolve = {
        let mut fields = lookup_inputs();
        replace(&mut fields, f("query", sized(2048)).optional());
        replace(
            &mut fields,
            f("queries", non_empty(sized(2048), 1000)).optional(),
        );
        replace(
            &mut fields,
            one_of("searchBy", &["key", "text", "variant", "mesh"], "key"),
        );
        fields.extend([
            bounded("detailLimit", 1, 1000, 100),
            bounded("maxDepth", 0, 32, 32),
            bounded("maxNodes", 1, 1_000_000, 100_000),
            bounded("maxEdges", 1, 5_000_000, 500_000),
            bounded("maxRoots", 1, 1_000_000, 100_000),
            bounded("maxScanSources", 1, 5_000_000, 1_000_000),
            bounded("maxIndexEdges", 1, 5_000_000, 1_000_000),
        ]);
        operation("unit_resolve", vec![fields])
    };

    vec![
        extract,
        operation("pack_info", vec![vec![pack(), report()]]),
        operation(
            "pack_list_files",
            vec![vec![pack(), f("pathPrefix", any_string()).optional(), f("glob", any_string()).optional()], page().into()],
        ),
        operation(
            "pack_read_file",
            vec![
                pack_file(),
                vec![
                    offset(),
                    bounded("limit", 1, 65536, 65536),
                    optional_name("extractTo"),
                    overwrite(),
                    report(),
                ],
            ],
        ),
        operation(
            "pack_search",
            vec![vec![
                pack(),
                f("query", sized(2048)).optional(),
                f("queries", non_empty(sized(2048), 1000)).optional(),
                flag("caseSensitive", false),
                flag("regex", false),
                f("fileGlob", any_string()).optional(),
                flag("content", true),
                bounded("maxResults", 1, 10000, 1000),
                report(),
            ]],
        ),
        operation(
            "pack_read_table",
            vec![vec![pack(), f("tablePath", name()), f("columns", array(name(), 1024)).optional()], page().into()],
        ),
        operation(
            "pack_query_table",
            vec![
                vec![
                    pack(),
                    f("tablePath", name()),
                    f("filters", array(filter(), 1000)).default(empty()),
                    f("columns", array(name(), 1024)).optional(),
                    f("sort", array(sort, 128)).default(empty()),
                ],
                page().into(),
            ],
        ),
        operation(
            "pack_create",
            vec![vec![
                output(),
                overwrite(),
                one_of("packType", &["mod", "movie"], "mod"),
                f("dependencies", Type::Array { item: Box::new(any_string()), min: None, max: None }).default(empty()),
                f(
                    "files",
                    Type::Array {
                        item: Box::new(Type::Object(Box::new(
                            Object::new(source_fields())
                                .refine(one_source, "create file requires exactly one of sourcePath or text"),
                        ))),
                        min: None,
                        max: None,
                    },
                )
                .default(empty()),
                report(),
            ]],
        ),
        operation(
            "pack_write_files",
            vec![vec![pack(), output(), overwrite(), f("files", non_empty(file_change(), 10000)), report()]],
        ),
        operation(
            "pack_patch_table",
            vec![vec![
                pack(),
                output(),
                f("tablePath", name()),
                overwrite(),
                f("patches", non_empty(patch(), 10000)),
                report(),
            ]],
        ),
        operation(
            "pack_validate",
            vec![
                vec![
                    pack(),
                    optional_name("baselinePackPath"),
                    flag("fullPayloads", false),
                    offset(),
                    limit(),
                    f("packPaths", array(name(), 512)).optional(),
                ],
                vanilla().into(),
                vec![report()],
            ],
        ),
        operation(
            "pack_clone",
            vec![vec![pack(), output(), overwrite(), flag("verifySha256", false), report()]],
        ),
        operation(
            "pack_diff",
            vec![
                vec![f("beforePath", name()), f("afterPath", name()), optional_packs()],
                vanilla().into(),
                vec![
                    flag("affectedUnits", false),
                    bounded("affectedMaxDepth", 0, 32, 32),
                    bounded("affectedMaxNodes", 1, 1_000_000, 100_000),
                    bounded("affectedMaxEdges", 1, 5_000_000, 500_000),
                    bounded("affectedMaxRoots", 1, 1_000_000, 100_000),
                    bounded("affectedMaxScanSources", 1, 5_000_000, 1_000_000),
                    bounded("affectedMaxIndexEdges", 1, 5_000_000, 1_000_000),
                    f("pathPrefix", any_string()).optional(),
                    f("glob", any_string()).optional(),
                    f("fileTypes", array(name(), 256)).optional(),
                    flag("details", false),
                    flag("detectMoves", true),
                    f("semanticOffset", at_least(0)).default(number(0)),
                    bounded("semanticLimit", 1, 1000, 100),
                ],
                page().into(),
            ],
        ),
        operation(
            "asset_resolve_references",
            vec![
                vec![packs()],
                vanilla().into(),
                vec![
                    f("roots", non_empty(Type::Union(vec![name(), row_root()]), 1000)),
                    one_of("traversal", &["direct", "recursive"], "recursive"),
                    bounded("maxDepth", 0, 32, 32),
                    bounded("maxNodes", 1, 10000, 10000),
                    bounded("maxEdges", 1, 50000, 50000),
                ],
                page().into(),
            ],
        ),
        operation(
            "asset_find_references",
            vec![
                vec![packs()],
                vanilla().into(),
                vec![
                    f("targetPath", name()),
                    bounded("maxNodes", 1, 10000, 10000),
                    bounded("maxEdges", 1, 50000, 50000),
                ],
                page().into(),
            ],
        ),
        subset,
        operation(
            "localization_lookup",
            vec![
                lookup_inputs(),
                vec![
                    one_of("searchBy", &["text", "locKey", "dbKey"], "text"),
                    f("tables", array(name(), 128)).optional(),
                    bounded("referenceLimit", 1, 1000, 100),
                ],
            ],
        ),
        unit_resolve,
        operation(
            "pack_texture_inspect",
            vec![
                pack_file(),
                vec![
                    bounded("mipLevel", 0, 31, 0),
                    f("surface", at_least(0)).default(number(0)),
                    optional_name("outputPath"),
                    overwrite(),
                    report(),
                ],
            ],
        ),
        operation(
            "pack_textures",
            vec![
                vec![pack(), optional_packs()],
                vanilla().into(),
                vec![f("glob", any_string()).optional(), flag("effective", false)],
                page().into(),
            ],
        ),
        operation(
            "asset_users",
            vec![
                vec![pack(), optional_packs()],
                vanilla().into(),
                vec![
                    optional_name("targetPath"),
                    f("targetPaths", non_empty(name(), 1000)).optional(),
                    bounded("maxDepth", 0, 32, 32),
                    bounded("maxNodes", 1, 10000, 10000),
                    bounded("maxEdges", 1, 50000, 50000),
                    bounded("maxRoots", 1, 10000, 10000),
                    bounded("maxWorkNodes", 1, 1_000_000, 100_000),
                    bounded("maxWorkEdges", 1, 5_000_000, 500_000),
                    bounded("maxScanSources", 1, 5_000_000, 1_000_000),
                    bounded("maxIndexEdges", 1, 5_000_000, 1_000_000),
                    f("unitKeys", non_empty(sized(256), 256))
                        .optional()
                        .describe("Exact main-unit or land-unit keys to scan, matched case-insensitively."),
                    f("rootGlob", sized(512))
                        .optional()
                        .describe("Case-insensitive glob matched against each normalized full internal visual-root path."),
                ],
                page().into(),
            ],
        ),
        operation(
            "rigid_inspect",
            vec![pack_file(), vec![offset(), limit(), flag("textureSlotsOnly", false), report()]],
        ),
        materials,
        operation(
            "rigid_patch",
            vec![pack_file(), vec![output(), overwrite(), f("edits", non_empty(rigid_edit, 1000)), report()]],
        ),
        operation("app_status", vec![]),
        operation("mods_list", vec![vec![flag("enabledOnly", false)], app_inputs().into()]),
        operation("presets_list", vec![app_inputs().into()]),
        operation("presets_get", vec![vec![f("preset", name())], app_inputs().into()]),
        operation("mods_set", vec![selection_inputs(), vec![flag("dryRun", false)], app_inputs().into()]),
        operation(
            "game_launch",
            vec![
                selection_inputs(),
                vec![
                    flag("temporary", false),
                    flag("continueLastSave", false),
                    optional_name("save"),
                    optional_name("game"),
                    f("options", launch_options).optional(),
                    bounded("launchTimeoutSeconds", 10, 3600, 900),
                    bounded("campaignLoadTimeoutSeconds", 10, 3600, 600),
                    flag("restart", false),
                    bounded("stopTimeoutSeconds", 1, 600, 30),
                ],
                app_inputs().into(),
            ],
        ),
        operation("game_stop", vec![vec![bounded("stopTimeoutSeconds", 1, 600, 30)], app_inputs().into()]),
    ]
}

/// Every operation and its request, in `operationSchemas` order.
pub fn operations() -> &'static [(&'static str, Object)] {
    static OPERATIONS: OnceLock<Vec<(&'static str, Object)>> = OnceLock::new();
    OPERATIONS.get_or_init(build)
}

pub fn request_schema(operation: &str) -> Option<&'static Object> {
    operations()
        .iter()
        .find(|(name, _)| *name == operation)
        .map(|(_, schema)| schema)
}
