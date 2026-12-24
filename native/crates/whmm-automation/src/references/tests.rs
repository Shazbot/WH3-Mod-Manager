// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Load order, duplicates, manifest packs and the bounded file pool, over the packs of the parity corpus.
use super::*;
use crate::policy::FilesystemPolicy;

const CORPUS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../test/fixtures/headlessParity/corpus"
);

fn corpus(path: &str) -> String {
    policy::resolve(&format!("{CORPUS}/{path}"))
}

fn context() -> Context {
    Context::new(FilesystemPolicy::new(None, None, Default::default()))
}

fn names(environment: &Environment) -> Vec<(String, &'static str)> {
    environment
        .providers
        .iter()
        .map(|p| {
            let path = p.pack.path().replace('\\', "/");
            let leaf = path.rsplit('/').next().unwrap_or_default().to_string();
            (leaf, p.kind.as_str())
        })
        .collect()
}

#[test]
fn manifest_packs_load_in_order_with_one_language() {
    let data = corpus("game/steamapps/common/Total War WARHAMMER III/data");
    let (base, again) = (corpus("base.pack"), corpus("base.pack"));
    let target = corpus("mod.pack");
    let context = context();
    let environment = prepare(
        &context,
        &Inputs {
            mod_packs: vec![&base, &target, &again],
            game_data: Some(&data),
            ..Inputs::default()
        },
    )
    .expect("environment");
    let expected = [
        ("vanilla_db.pack", "vanilla"),
        ("vanilla_assets.pack", "vanilla"),
        ("local_en.pack", "vanilla"),
        ("base.pack", "mod"),
        ("mod.pack", "mod"),
    ];
    let expected: Vec<(String, &str)> = expected.map(|(n, k)| (n.to_string(), k)).into();
    assert_eq!(names(&environment), expected);
    // The dropped language stays among the files an output must differ from.
    assert!(environment
        .source_paths
        .iter()
        .any(|p| p.ends_with("local_fr.pack")));

    let found =
        resolve_asset(&environment, "VariantMeshes/_textures/diffuse.dds", false).expect("resolve");
    assert_eq!(found.status, Status::Found);
    let winner = found.winner().expect("winner");
    assert_eq!(winner.provider, 4);
    assert_eq!(found.shadowed().count(), found.candidates.len() - 1);
    let missing = resolve_asset(&environment, "nothing/here.dds", true).expect("resolve");
    assert_eq!((missing.status, missing.winner()), (Status::Missing, None));
}

/// A pack named in the request is kept, whatever its language.
#[test]
fn explicit_vanilla_packs_are_never_dropped() {
    let data = corpus("game/steamapps/common/Total War WARHAMMER III/data");
    let french = format!("{data}/local_fr.pack");
    let target = corpus("mod.pack");
    let context = context();
    let environment = prepare(
        &context,
        &Inputs {
            mod_packs: vec![&target],
            vanilla_packs: vec![&french],
            game_data: Some(&data),
            ..Inputs::default()
        },
    )
    .expect("environment");
    assert_eq!(
        names(&environment)[0],
        ("local_fr.pack".to_string(), "vanilla")
    );
    assert_eq!(environment.providers.len(), 5);
}

#[test]
fn one_language_keeps_english_else_the_first() {
    let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let kept = one_language(list(&[
        "a.pack",
        "local_br.pack",
        "local_en.pack",
        "b.pack",
    ]));
    assert_eq!(kept, list(&["a.pack", "local_en.pack", "b.pack"]));
    let kept = one_language(list(&["local_br.pack", "a.pack", "local_zh.pack"]));
    assert_eq!(kept, list(&["local_br.pack", "a.pack"]));
}

#[test]
fn no_more_files_stay_open_than_the_limit() {
    let folder = std::env::temp_dir().join(format!("whmm-pool-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("folder");
    let source = std::fs::read(corpus("mod.pack")).expect("corpus");
    let paths: Vec<String> = (0..files::MAX_OPEN_FILES + 10)
        .map(|i| {
            let path = folder.join(format!("{i}.pack"));
            std::fs::write(&path, &source).expect("copy");
            path.to_string_lossy().into_owned()
        })
        .collect();
    let context = context();
    let environment = prepare(
        &context,
        &Inputs {
            mod_packs: paths.iter().map(String::as_str).collect(),
            ..Inputs::default()
        },
    )
    .expect("environment");
    for provider in &environment.providers {
        environment
            .files
            .payload(&context, &provider.pack, 0)
            .expect("payload");
    }
    assert_eq!(environment.files.open_count(), files::MAX_OPEN_FILES);
    drop(environment);
    let _ = std::fs::remove_dir_all(folder);
}
