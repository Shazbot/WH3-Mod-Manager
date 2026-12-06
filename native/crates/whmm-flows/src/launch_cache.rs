//! Version 17 of the launch-flow cache. Every lookup starts from disk so external invalidation is visible.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use whmm_core::{fs_safe, js::node_mtime_ms, zstd_codec};

use crate::context::{FlowEnvironment, ModRef};
use crate::json::Json;
use crate::launch::LaunchOptions;
use crate::nodes::nativepatch::hashing::sha256_hex;
use crate::paths::{basename, join};

const VERSION: u32 = 17;
const FILE_NAME: &str = "flow-execution-cache.bin";

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheOptions {
    pub user_data_path: PathBuf,
    pub app_version: String,
    pub schema_path: String,
    #[serde(default)]
    pub load_orders: BTreeMap<String, f64>,
    #[serde(default)]
    pub legacy_vanilla_names: Vec<String>,
    #[serde(default)]
    pub pack_data_overwrites: Json,
    #[serde(default)]
    pub diagnostics: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    version: u32,
    by_game: BTreeMap<String, Value>,
}

#[derive(Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct OutputStamp {
    file_name: String,
    size: f64,
    mtime_ms: f64,
}

#[derive(Serialize, PartialEq, Debug)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum Check {
    Hit {
        reusable: bool,
        pack_paths: Vec<String>,
    },
    Miss {
        reusable: bool,
        reason: &'static str,
        file_names: Vec<String>,
    },
}

impl Check {
    fn miss(reason: &'static str, file_names: Vec<String>) -> Self {
        Self::Miss {
            reusable: false,
            reason,
            file_names,
        }
    }
}

fn stamp(path: &Path) -> Option<(f64, f64)> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some((
        metadata.len() as f64,
        node_mtime_ms(metadata.modified().ok()?)?,
    ))
}

fn stamped_path(path: &str) -> Option<Value> {
    let (size, mtime_ms) = stamp(Path::new(path))?;
    Some(json!({ "path": path, "size": size, "mtimeMs": mtime_ms }))
}

fn canonical_hash(mut value: Value) -> String {
    value.sort_all_objects();
    sha256_hex(value.to_string().as_bytes())
}

fn key(
    env: &FlowEnvironment,
    mods: &[ModRef],
    options: &LaunchOptions,
    config: &CacheOptions,
) -> Option<String> {
    let mut enabled = Vec::with_capacity(mods.len());
    for item in mods {
        let mut entry = stamped_path(&item.path)?;
        entry["name"] = json!(item.name);
        entry["loadOrder"] = json!(config.load_orders.get(&item.path));
        enabled.push((&item.path, entry));
    }
    enabled.sort_by_key(|(path, _)| *path);
    let enabled: Vec<_> = enabled.into_iter().map(|(_, entry)| entry).collect();
    let launch_paths: HashSet<_> = mods.iter().map(|item| item.path.as_str()).collect();
    let mut other_mods = BTreeSet::new();
    for item in env
        .app_data
        .all_mods
        .iter()
        .chain(&env.app_data.enabled_mods)
        .chain(&env.native_patch_packs)
        .filter(|item| !launch_paths.contains(item.path.as_str()))
    {
        other_mods.insert((&item.path, &item.name));
    }
    let other_mods: Vec<_> = other_mods
        .into_iter()
        .map(|(path, name)| {
            let mut entry = stamped_path(path)?;
            entry["name"] = json!(name);
            Some(entry)
        })
        .collect::<Option<_>>()?;
    // Pack source nodes use the first exact name match in the all-mods list.
    let mut source_paths_by_name = BTreeMap::new();
    for item in &env.app_data.all_mods {
        source_paths_by_name.entry(&item.name).or_insert(&item.path);
    }
    let identities = |items: &[ModRef]| {
        items
            .iter()
            .map(|item| json!({"path": item.path, "name": item.name}))
            .collect::<Vec<_>>()
    };

    let manifest = fs::read(join(&env.data_folder, "manifest.txt")).ok()?;
    let manifest_text = String::from_utf8_lossy(&manifest);
    let vanilla_names: BTreeSet<&str> = env
        .app_data
        .all_vanilla_pack_names
        .iter()
        .map(String::as_str)
        .chain(config.legacy_vanilla_names.iter().map(String::as_str))
        .chain(
            manifest_text
                .lines()
                .filter_map(|line| line.split_whitespace().next())
                .filter(|name| name.to_ascii_lowercase().ends_with(".pack")),
        )
        .collect();
    let vanilla_packs: Vec<_> = vanilla_names
        .into_iter()
        .map(|name| {
            let mut entry = stamped_path(&join(&env.data_folder, name))?;
            entry["name"] = json!(name);
            Some(entry)
        })
        .collect::<Option<_>>()?;
    let runtime = match &env.onnx_runtime_path {
        Some(path) => stamped_path(path)?,
        None => Value::Null,
    };

    Some(canonical_hash(json!({
        "cacheVersion": VERSION,
        "appVersion": config.app_version,
        "game": env.app_data.current_game,
        "gamePath": env.game_path,
        "dataFolder": env.data_folder,
        "enabledMods": enabled,
        "launchOrder": mods.iter().map(|item| &item.path).collect::<Vec<_>>(),
        "flowModLoadOrder": env.mod_load_order,
        "flowEnabledMods": identities(&env.app_data.enabled_mods),
        "otherMods": other_mods,
        "sourcePathsByName": source_paths_by_name,
        "nativePatchPackOrder": identities(&env.native_patch_packs),
        "vanillaPacks": vanilla_packs,
        "vanillaOrder": env.app_data.all_vanilla_pack_names,
        "manifestHash": sha256_hex(&manifest),
        "schema": stamped_path(&config.schema_path)?,
        "defaultTableVersionsHash": canonical_hash(serde_json::to_value(&env.default_table_versions).ok()?),
        "userFlowOptions": options.user_flow_options,
        "packDataOverwrites": config.pack_data_overwrites,
        "packPathSubstitutes": options.pack_path_substitutes,
        "moddersPrefix": env.app_data.modders_prefix,
        "onnxRuntime": runtime,
    })))
}

fn capture(directory: &str, paths: &[String]) -> Option<Vec<OutputStamp>> {
    let mut seen = HashSet::new();
    paths
        .iter()
        .map(|path| basename(path))
        .filter(|&name| seen.insert(name))
        .map(|name| {
            let (size, mtime_ms) = stamp(Path::new(&join(directory, name)))?;
            Some(OutputStamp {
                file_name: name.to_owned(),
                size,
                mtime_ms,
            })
        })
        .collect()
}

fn check(directory: &str, stamps: Option<&Value>) -> Check {
    let Some(stamps) = stamps.and_then(Value::as_array) else {
        return Check::miss("the entry has no output stamps", Vec::new());
    };
    let mut paths = Vec::new();
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    for stamp_value in stamps {
        let value = stamp_value.get("fileName");
        let name = value
            .and_then(Value::as_str)
            .filter(|name| !matches!(*name, "" | "." | "..") && !name.contains(['/', '\\']));
        let size = stamp_value
            .get("size")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
        let modified = stamp_value
            .get("mtimeMs")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite());
        let (Some(name), Some(size), Some(modified)) = (name, size, modified) else {
            let shown = value
                .and_then(|value| serde_json::from_value::<Json>(value.clone()).ok())
                .map_or_else(|| "undefined".into(), |value| value.to_js_string());
            return Check::miss("an output stamp is malformed", vec![shown]);
        };
        let path = join(directory, name);
        match stamp(Path::new(&path)) {
            None => missing.push(name.to_owned()),
            Some(current) if current != (size, modified) => changed.push(name.to_owned()),
            Some(_) => {}
        }
        paths.push(path);
    }
    if !missing.is_empty() {
        return Check::miss("missing", missing);
    }
    if !changed.is_empty() {
        return Check::miss("changed since they were cached", changed);
    }
    Check::Hit {
        reusable: true,
        pack_paths: paths,
    }
}

fn read_any_version(path: &Path) -> Option<CacheFile> {
    fs::read(path)
        .ok()
        .and_then(|bytes| zstd_codec::decompress_complete(&bytes).ok())
        .and_then(|bytes| serde_json::from_slice::<CacheFile>(&bytes).ok())
}

fn read(path: &Path) -> CacheFile {
    read_any_version(path)
        .filter(|cache| cache.version == VERSION)
        .unwrap_or_else(|| CacheFile {
            version: VERSION,
            ..CacheFile::default()
        })
}

pub fn invalidate(user_data: &Path, game: &str) -> Result<bool, String> {
    let path = user_data.join(FILE_NAME);
    let Some(mut cache) =
        read_any_version(&path).filter(|cache| matches!(cache.version, 16 | VERSION))
    else {
        return Ok(false);
    };
    if cache.by_game.remove(game).is_none() {
        return Ok(false);
    }
    write(&path, &cache)?;
    Ok(true)
}

fn write(path: &Path, file: &CacheFile) -> Result<(), String> {
    let bytes = serde_json::to_vec(file).map_err(|error| error.to_string())?;
    let compressed = zstd_codec::compress(&bytes, 1)?;
    fs_safe::write_file_safely(path, &compressed).map_err(|error| error.to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheReport {
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CacheReport {
    pub fn action(action: &'static str) -> Self {
        Self {
            action,
            entry: None,
            checks: None,
            error: None,
        }
    }
}

pub struct Hit {
    pub mods_with_flows: Vec<String>,
    pub pack_paths: Vec<String>,
    pub replaced_pack_paths: Vec<String>,
    pub report: CacheReport,
}

pub struct Session {
    path: PathBuf,
    game: String,
    signature: String,
    file: CacheFile,
    diagnostics: bool,
}

impl Session {
    pub fn open(env: &FlowEnvironment, mods: &[ModRef], options: &LaunchOptions) -> Option<Self> {
        let config = options.cache.as_ref()?;
        let signature = key(env, mods, options, config)?;
        let path = config.user_data_path.join(FILE_NAME);
        Some(Self {
            file: read(&path),
            path,
            game: env.app_data.current_game.clone(),
            signature,
            diagnostics: config.diagnostics,
        })
    }

    pub fn hit(&self, directory: &str, mods: &[ModRef]) -> Option<Hit> {
        let entry = self.file.by_game.get(&self.game)?;
        if entry.get("signatureHash")?.as_str()? != self.signature
            || entry
                .get("hasRuntimeNativePatchContributions")
                .and_then(Value::as_bool)
                == Some(true)
        {
            return None;
        }
        let cached = entry.get("modsWithFlows")?.as_array()?;
        let report = CacheReport {
            action: "hit",
            entry: Some(entry.clone()),
            checks: None,
            error: None,
        };
        if cached.is_empty() {
            return Some(Hit {
                mods_with_flows: Vec::new(),
                pack_paths: Vec::new(),
                replaced_pack_paths: Vec::new(),
                report,
            });
        }
        fs::create_dir_all(directory).ok()?;
        let Check::Hit { pack_paths, .. } = check(directory, entry.get("createdFlowPackFiles"))
        else {
            return None;
        };
        let mods_with_flows = mods
            .iter()
            .filter(|item| {
                cached.iter().any(|entry| {
                    entry.get("path").and_then(Value::as_str) == Some(item.path.as_str())
                })
            })
            .map(|item| item.name.clone())
            .collect();
        let replaced_pack_paths = entry
            .get("replacedPackPaths")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Some(Hit {
            mods_with_flows,
            pack_paths,
            replaced_pack_paths,
            report,
        })
    }

    pub fn store(
        mut self,
        directory: &str,
        created_at: i64,
        mods: &[&ModRef],
        packs: &[String],
        replaced: &[String],
        runtime_patches: bool,
    ) -> CacheReport {
        let mut report = match capture(directory, packs) {
            Some(stamps) => {
                let checks = (self.diagnostics && !mods.is_empty())
                    .then(|| fixture_checks(directory, packs, &stamps));
                let mut entry = json!({
                    "signatureHash": self.signature, "createdAt": created_at,
                    "modsWithFlows": mods.iter().map(|item| json!({"path": item.path, "name": item.name})).collect::<Vec<_>>(),
                    "createdFlowPackFiles": stamps,
                });
                if !mods.is_empty() {
                    entry["replacedPackPaths"] = json!(replaced);
                    entry["hasRuntimeNativePatchContributions"] = json!(runtime_patches);
                }
                self.file.by_game.insert(self.game, entry.clone());
                CacheReport {
                    action: if mods.is_empty() {
                        "no-flow-mods"
                    } else {
                        "stored"
                    },
                    entry: Some(entry),
                    checks,
                    error: None,
                }
            }
            None => {
                self.file.by_game.remove(&self.game);
                CacheReport::action("removed")
            }
        };
        report.error = write(&self.path, &self.file).err();
        report
    }
}

fn fixture_checks(directory: &str, paths: &[String], stamps: &[OutputStamp]) -> Vec<Value> {
    let stamps_json = json!(stamps);
    let mut checks =
        vec![json!({"case":"as stored", "result":check(directory, Some(&stamps_json))})];
    if let Some(first) = stamps.first() {
        for (field, label, value) in [
            ("size", "size changed", first.size + 1.0),
            ("mtimeMs", "mtime changed", first.mtime_ms + 1.0),
        ] {
            let mut changed = stamps_json.clone();
            changed[0][field] = json!(value);
            checks.push(json!({"case":label, "result":check(directory, Some(&changed))}));
        }
    }
    let mut missing = stamps_json.as_array().cloned().unwrap_or_default();
    missing.push(json!({"fileName":"gone.pack","size":1,"mtimeMs":1}));
    checks.extend([
        json!({"case":"output missing", "result":check(directory, Some(&json!(missing)))}),
        json!({"case":"path in file name", "result":check(directory, Some(&json!([{"fileName":"..\\x.pack","size":1,"mtimeMs":1}])))}),
        json!({"case":"no stamps", "result":check(directory, None)}),
    ]);
    let mut vanished = paths.to_vec();
    vanished.push(join(directory, "vanished.pack"));
    let stored = capture(directory, &vanished).is_some();
    checks.push(json!({"case":"stamping an output that vanished", "result":{"stored":stored,"entryKept":stored}}));
    checks.push(json!({"case":"stamps are repeatable", "result":capture(directory, paths).as_deref() == Some(stamps)}));
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AppData, RunKind};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, SystemTime};

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "whmm-flow-cache-v17-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, name: &str, data: &[u8]) -> String {
            let path = self.0.join(name);
            fs::write(&path, data).unwrap();
            path.to_str().unwrap().to_owned()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn json_text(text: &str) -> Json {
        Json::parse(text).unwrap()
    }

    struct Fixture {
        temp: Temp,
        env: FlowEnvironment,
        mods: Vec<ModRef>,
        config: CacheOptions,
        options: LaunchOptions,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = Temp::new();
            let root = temp.0.to_str().unwrap().to_owned();
            let mods = vec![
                ModRef {
                    name: "one.pack".into(),
                    path: temp.file("one.pack", b"one"),
                },
                ModRef {
                    name: "two.pack".into(),
                    path: temp.file("two.pack", b"two"),
                },
            ];
            let all_mods = vec![
                ModRef {
                    name: "other.pack".into(),
                    path: temp.file("other.pack", b"extra"),
                },
                ModRef {
                    name: "unused.pack".into(),
                    path: temp.file("unused.pack", b"unused"),
                },
            ];
            temp.file("manifest.txt", b"extra_vanilla.pack\n");
            temp.file("extra_vanilla.pack", b"vanilla");
            temp.file("data.pack", b"legacy");
            let env = FlowEnvironment {
                kind: RunKind::Launch,
                game_path: root.clone(),
                data_folder: root.clone(),
                mods_folder: root,
                app_data: AppData {
                    current_game: "wh3".into(),
                    enabled_mods: mods.clone(),
                    all_mods,
                    all_vanilla_pack_names: vec!["extra_vanilla.pack".into()],
                    modders_prefix: "example".into(),
                },
                schemas: Json::Null,
                default_table_versions: json_text(r#"{"units":1}"#),
                vanilla_db_cache_path: None,
                mod_load_order: mods.iter().map(|item| item.path.clone()).collect(),
                native_patch_packs: Vec::new(),
                deep_clone_references: Json::Null,
                vanilla_pack_index_path: None,
                onnx_runtime_path: Some(temp.file("onnxruntime.dll", b"runtime")),
            };
            let config = CacheOptions {
                user_data_path: temp.0.clone(),
                app_version: "1.2.3".into(),
                schema_path: temp.file("schema.json", b"schema"),
                load_orders: BTreeMap::new(),
                legacy_vanilla_names: vec!["data.pack".into()],
                pack_data_overwrites: json_text(r#"{"two":true,"one":false}"#),
                diagnostics: false,
            };
            let options = LaunchOptions {
                user_flow_options: json_text(r#"{"one":{"b":2,"a":1},"two":[]}"#),
                ..LaunchOptions::default()
            };
            Self {
                temp,
                env,
                mods,
                config,
                options,
            }
        }

        fn key(&self) -> String {
            key(&self.env, &self.mods, &self.options, &self.config).unwrap()
        }
    }

    #[test]
    fn canonical_keys_are_stable_across_property_and_unordered_pack_order() {
        let mut f = Fixture::new();
        let original = f.key();
        f.options.user_flow_options = json_text(r#"{"two":[],"one":{"a":1,"b":2}}"#);
        f.config.pack_data_overwrites = json_text(r#"{"one":false,"two":true}"#);
        f.env.app_data.all_mods.reverse();
        f.env.schemas = json_text(r#"{"unrelated":2}"#);
        f.config.diagnostics = true;
        assert_eq!(f.key(), original);
    }

    #[test]
    fn schema_default_versions_and_v17_key_match_the_ts_fixture() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap();
        if std::env::var("WHMM_FLOW_KEY_FIXTURE_CHILD").as_deref() != Ok("1") {
            let temp = Temp::new();
            let fixture = temp.0.join("fixture");
            for relative in [
                "mods/one.pack",
                "mods/two.pack",
                "mods/other.pack",
                "mods/unused.pack",
                "data/manifest.txt",
                "onnxruntime.dll",
                "schema-stamp.bin",
            ] {
                let source = repo
                    .join("test/fixtures/cacheParity/flow-key")
                    .join(relative);
                let target = fixture.join(relative);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::copy(source, &target).unwrap();
                fs::File::options()
                    .write(true)
                    .open(target)
                    .unwrap()
                    .set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_000))
                    .unwrap();
            }
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("--exact")
                .arg(
                    "launch_cache::tests::schema_default_versions_and_v17_key_match_the_ts_fixture",
                )
                .arg("--nocapture")
                .current_dir(&temp.0)
                .env("WHMM_FLOW_KEY_FIXTURE_CHILD", "1")
                .env(
                    "WHMM_WRITE_CACHE_GOLDENS",
                    std::env::var("WHMM_WRITE_CACHE_GOLDENS").unwrap_or_default(),
                )
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "isolated flow-key fixture failed:\n{stdout}\n{stderr}");
            assert!(
                stdout.contains("running 1 test")
                    && stdout.contains("launch_cache::tests::schema_default_versions_and_v17_key_match_the_ts_fixture ... ok"),
                "child did not select the expected test:\n{stdout}\n{stderr}"
            );
            return;
        }

        let mut f = Fixture::new();
        let path = |relative: &str| format!("fixture/{relative}");
        f.mods = vec![
            ModRef {
                name: "one.pack".into(),
                path: path("mods/one.pack"),
            },
            ModRef {
                name: "two.pack".into(),
                path: path("mods/two.pack"),
            },
        ];
        f.env.app_data.enabled_mods = f.mods.clone();
        f.env.app_data.all_mods = vec![
            ModRef {
                name: "other.pack".into(),
                path: path("mods/other.pack"),
            },
            ModRef {
                name: "unused.pack".into(),
                path: path("mods/unused.pack"),
            },
        ];
        f.env.mod_load_order = f.mods.iter().map(|item| item.path.clone()).collect();
        f.env.game_path = "fixture/game".into();
        f.env.data_folder = "fixture/data".into();
        f.env.mods_folder = "fixture/mods".into();
        f.env.app_data.all_vanilla_pack_names.clear();
        f.config.legacy_vanilla_names.clear();
        f.env.onnx_runtime_path = Some(path("onnxruntime.dll"));
        f.config.schema_path = path("schema-stamp.bin");

        let version_fixture: Value = serde_json::from_slice(
            &fs::read(repo.join("test/fixtures/cacheParity/default-versions/store/golden.json"))
                .unwrap(),
        )
        .unwrap();
        let versions = version_fixture["versions"].clone();
        let changed = {
            let mut value = versions.clone();
            value["versioned_tables"] = json!(5);
            value
        };
        let cases = [
            ("ts-default-map", Some(versions.clone())),
            ("empty-map", Some(json!({}))),
            ("missing-map", None),
            ("changed-version", Some(changed)),
        ];
        let mut keys = serde_json::Map::new();
        for (name, value) in cases {
            f.env.default_table_versions =
                Json::parse(&value.unwrap_or(Value::Null).to_string()).unwrap();
            keys.insert(name.into(), json!(f.key()));
        }
        let schema_stamp = stamped_path(&f.config.schema_path).unwrap();
        let version_hash = canonical_hash(versions);
        let actual = json!({
            "cacheVersion": VERSION,
            "signatureHashes": keys,
            "schema": schema_stamp,
            "defaultTableVersionsHash": version_hash,
        });
        let golden_path = repo.join("test/fixtures/cacheParity/flow-key/golden.json");
        if std::env::var("WHMM_WRITE_CACHE_GOLDENS").as_deref() == Ok("1") {
            fs::write(&golden_path, serde_json::to_vec_pretty(&actual).unwrap()).unwrap();
        } else {
            let expected: Value = serde_json::from_slice(&fs::read(golden_path).unwrap()).unwrap();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn launch_options_schema_order_and_runtime_identity_invalidate_the_key() {
        let f = Fixture::new();
        let original = f.key();
        let mut config = f.config.clone();
        config.app_version = "2.0.0".into();
        assert_ne!(key(&f.env, &f.mods, &f.options, &config).unwrap(), original);
        config = f.config.clone();
        config.load_orders.insert(f.mods[0].path.clone(), 42.0);
        assert_ne!(key(&f.env, &f.mods, &f.options, &config).unwrap(), original);
        config = f.config.clone();
        config.pack_data_overwrites = json_text(r#"{"one":true}"#);
        assert_ne!(key(&f.env, &f.mods, &f.options, &config).unwrap(), original);
        config = f.config.clone();
        config.schema_path = f.temp.file("other-schema.json", b"schema");
        assert_ne!(key(&f.env, &f.mods, &f.options, &config).unwrap(), original);

        let mut environment = f.env.clone();
        environment.default_table_versions = json_text(r#"{"units":2}"#);
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );
        environment = f.env.clone();
        environment.app_data.enabled_mods.clear();
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );
        environment = f.env.clone();
        environment.app_data.modders_prefix = "changed".into();
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );
        environment = f.env.clone();
        environment.onnx_runtime_path = None;
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );
        environment = f.env.clone();
        environment.app_data.current_game = "wh2".into();
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );
        environment = f.env.clone();
        environment.game_path.push_str("/other");
        assert_ne!(
            key(&environment, &f.mods, &f.options, &f.config).unwrap(),
            original
        );

        let mut changed = f.mods.clone();
        changed[0].name.push_str(".backup");
        assert_ne!(
            key(&f.env, &changed, &f.options, &f.config).unwrap(),
            original
        );
        let mut reversed = f.mods.clone();
        reversed.reverse();
        assert_ne!(
            key(&f.env, &reversed, &f.options, &f.config).unwrap(),
            original
        );
        let options = LaunchOptions {
            user_flow_options: Json::Null,
            ..f.options.clone()
        };
        assert_ne!(key(&f.env, &f.mods, &options, &f.config).unwrap(), original);
        let mut options = f.options.clone();
        options
            .pack_path_substitutes
            .insert(f.mods[0].path.clone(), f.mods[1].path.clone());
        assert_ne!(key(&f.env, &f.mods, &options, &f.config).unwrap(), original);
    }

    #[test]
    fn file_stamps_and_manifest_contents_invalidate_the_key_and_failed_stats_deactivate_it() {
        let f = Fixture::new();
        for name in [
            "one.pack",
            "other.pack",
            "extra_vanilla.pack",
            "data.pack",
            "schema.json",
            "onnxruntime.dll",
        ] {
            let before = f.key();
            let path = f.temp.0.join(name);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(30))
                .unwrap();
            assert_ne!(f.key(), before, "mtime of {name}");
            let before = f.key();
            fs::write(&path, b"longer changed bytes").unwrap();
            assert_ne!(f.key(), before, "size of {name}");
        }
        let before = f.key();
        f.temp.file("manifest.txt", b"extra_vanilla.pack \n");
        assert_ne!(f.key(), before);
        fs::remove_file(f.temp.0.join("other.pack")).unwrap();
        assert!(key(&f.env, &f.mods, &f.options, &f.config).is_none());
    }

    #[test]
    fn version_mismatch_and_corruption_are_misses_and_atomic_write_leaves_no_partial_file() {
        let temp = Temp::new();
        let path = temp.0.join(FILE_NAME);
        fs::write(&path, b"garbage").unwrap();
        assert!(read(&path).by_game.is_empty());
        let mut cache = CacheFile {
            version: 16,
            ..CacheFile::default()
        };
        cache
            .by_game
            .insert("wh3".into(), json!({"signatureHash": "old"}));
        write(&path, &cache).unwrap();
        assert!(read(&path).by_game.is_empty());
        cache.version = VERSION;
        write(&path, &cache).unwrap();
        assert_eq!(read(&path).by_game, cache.by_game);
        let mut truncated = fs::read(&path).unwrap();
        truncated.pop();
        fs::write(&path, truncated).unwrap();
        assert!(read(&path).by_game.is_empty());
        let blocked = temp.0.join("blocked");
        fs::create_dir(&blocked).unwrap();
        fs::write(blocked.join("marker"), b"keep").unwrap();
        assert!(write(&blocked, &cache).is_err());
        assert_eq!(fs::read(blocked.join("marker")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2);
    }

    #[test]
    fn invalidation_removes_only_the_selected_game_from_either_version() {
        let temp = Temp::new();
        let path = temp.0.join(FILE_NAME);
        for version in [16, VERSION] {
            let cache = CacheFile {
                version,
                by_game: BTreeMap::from([
                    ("wh3".into(), json!({"signatureHash": "remove"})),
                    ("wh2".into(), json!({"signatureHash": "keep"})),
                ]),
            };
            write(&path, &cache).unwrap();
            assert!(invalidate(&temp.0, "wh3").unwrap());
            assert!(!invalidate(&temp.0, "wh3").unwrap());
            let retained = read_any_version(&path).unwrap();
            assert_eq!(retained.version, version);
            assert_eq!(
                retained.by_game,
                BTreeMap::from([("wh2".into(), json!({"signatureHash": "keep"}))])
            );
        }
    }

    #[test]
    fn missing_beats_changed_and_an_unstampable_output_removes_its_old_entry() {
        let mut f = Fixture::new();
        f.options.cache = Some(f.config.clone());
        let first = f.temp.file("out.pack", b"output");
        let files = vec![first.clone()];
        let stamps = capture(&f.env.game_path, &files).unwrap();
        let mut altered = json!(stamps);
        altered[0]["size"] = json!(0);
        altered
            .as_array_mut()
            .unwrap()
            .push(json!({"fileName":"missing.pack","size":1,"mtimeMs":1}));
        assert_eq!(
            check(&f.env.game_path, Some(&altered)),
            Check::miss("missing", vec!["missing.pack".into()])
        );
        let make_session = || Session::open(&f.env, &f.mods, &f.options).unwrap();
        assert_eq!(
            make_session()
                .store(&f.env.game_path, 0, &[&f.mods[0]], &files, &[], false)
                .action,
            "stored"
        );
        assert!(make_session().hit(&f.env.game_path, &f.mods).is_some());
        assert_eq!(
            make_session()
                .store(&f.env.game_path, 0, &[&f.mods[0]], &files, &[], true)
                .action,
            "stored"
        );
        assert!(make_session().hit(&f.env.game_path, &f.mods).is_none());
        fs::remove_file(first).unwrap();
        assert_eq!(
            make_session()
                .store(&f.env.game_path, 0, &[&f.mods[0]], &files, &[], false)
                .action,
            "removed"
        );
        assert!(read(&f.temp.0.join(FILE_NAME)).by_game.is_empty());
    }
}
