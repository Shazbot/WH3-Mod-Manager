//! The filesystem policy: what it refuses and what a publication leaves behind.
mod common;

use std::path::Path;

use common::{context, link_dir, Workspace};
use whmm_automation::policy::{contains_path, normalize_internal_pack_path, AtomicOutput, Step};
use whmm_automation::{Code, Context};

fn publish(
    context: &Context,
    output: &str,
    overwrite: bool,
    sources: &[String],
    produce: Step<'_>,
) -> whmm_automation::Result<String> {
    context.policy.with_atomic_output(
        AtomicOutput {
            output_path: output,
            overwrite,
            source_paths: sources,
        },
        produce,
        None,
    )
}

fn writing(text: &'static str) -> Step<'static> {
    Box::new(move |path| {
        std::fs::write(path, text).unwrap();
        Ok(())
    })
}

/// The names in a folder.
fn names(folder: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn reads_and_writes_stay_inside_their_roots_through_links_and_parents() {
    let space = Workspace::new();
    let root = space.mkdir("root");
    let outside = space.mkdir("outside");
    let secret = space.write("outside/secret.txt", b"secret");
    link_dir(&outside, &space.path("root/escape"));
    let context = context(Some(&[&root]), Some(&[&root]));
    for path in [
        secret.clone(),
        space.path("root/escape/secret.txt"),
        space.path("root/../outside/secret.txt"),
    ] {
        let error = context.policy.assert_read_path(&path).unwrap_err();
        assert_eq!(
            (error.code, error.message.as_str()),
            (
                Code::IoAccess,
                "Read path is outside the allowed filesystem roots"
            )
        );
    }
    for path in [
        space.path("root/escape/new/out.txt"),
        space.path("root/a/../../outside/out.txt"),
    ] {
        let error = publish(&context, &path, true, &[], writing("x")).unwrap_err();
        assert_eq!(
            error.message,
            "Write path is outside the allowed filesystem roots"
        );
        let error = context.policy.assert_read_target_path(&path).unwrap_err();
        assert_eq!(
            error.message,
            "Read path is outside the allowed filesystem roots"
        );
    }
    assert_eq!(names(&outside), ["secret.txt"]);
}

#[test]
fn a_parent_replaced_by_a_link_during_the_operation_publishes_nothing() {
    let space = Workspace::new();
    let root = space.mkdir("root");
    let sub = space.mkdir("root/sub");
    let outside = space.mkdir("outside");
    let context = context(Some(&[&root]), Some(&[&root]));
    let (moved, outside_path) = (space.path("root/sub.old"), outside.clone());
    let produce: Step<'_> = Box::new(move |path| {
        std::fs::write(path, "data").unwrap();
        std::fs::rename(&sub, &moved).unwrap();
        link_dir(&outside_path, &sub);
        Ok(())
    });
    let error = publish(
        &context,
        &space.path("root/sub/out.txt"),
        false,
        &[],
        produce,
    )
    .unwrap_err();
    assert_eq!(error.code, Code::IoAccess);
    assert_eq!(
        error.message,
        "Write path is outside the allowed filesystem roots"
    );
    assert!(names(&outside).is_empty());
}

#[test]
fn outputs_never_alias_sources_or_each_other() {
    let space = Workspace::new();
    let source = space.write("a.pack", b"source");
    let hard = space.path("hard.pack");
    std::fs::hard_link(&source, &hard).unwrap();
    let context = context(None, None);
    let sources = [source.clone()];
    let error = publish(&context, &source, true, &sources, writing("x")).unwrap_err();
    assert_eq!(
        (error.code, error.message.as_str()),
        (Code::Conflict, "Output path aliases a source file")
    );
    let error = publish(&context, &hard, true, &sources, writing("x")).unwrap_err();
    assert_eq!(
        error.message,
        "Output path is a hard-link alias of a source file"
    );
    let error = context
        .policy
        .assert_outputs_distinct(&[space.path("o"), space.path("./o")])
        .unwrap_err();
    assert_eq!(error.message, "Output paths must be distinct");
    let error = context
        .policy
        .assert_outputs_distinct(&[source.clone(), hard])
        .unwrap_err();
    assert_eq!(error.message, "Output paths are hard-link aliases");
    assert_eq!(std::fs::read(source).unwrap(), b"source");
}

#[cfg(unix)]
#[test]
fn a_symlink_is_never_written_through() {
    let space = Workspace::new();
    let target = space.write("target.txt", b"keep");
    let link = space.path("link.txt");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = publish(&context(None, None), &link, true, &[], writing("x")).unwrap_err();
    assert_eq!(
        error.message,
        "Writing through a symbolic-link output path is not allowed"
    );
    assert_eq!(std::fs::read(target).unwrap(), b"keep");
}

#[test]
fn publication_is_atomic_and_leaves_no_temporary_file() {
    let space = Workspace::new();
    let folder = space.mkdir("out");
    let context = context(None, None);
    let output = space.path("out/a.txt");
    assert_eq!(
        publish(&context, &output, false, &[], writing("one")).unwrap(),
        output
    );
    let error = publish(&context, &output, false, &[], writing("two")).unwrap_err();
    assert_eq!(error.message, format!("Output already exists: {output}"));
    publish(&context, &output, true, &[], writing("three")).unwrap();
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "three");

    // Another process creates the destination while we produce.
    let raced = space.path("out/b.txt");
    let other = raced.clone();
    let produce: Step<'_> = Box::new(move |path| {
        std::fs::write(path, "mine").unwrap();
        std::fs::write(&other, "theirs").unwrap();
        Ok(())
    });
    let error = publish(&context, &raced, false, &[], produce).unwrap_err();
    assert_eq!(error.code, Code::Conflict);
    assert!(
        error
            .message
            .starts_with("EEXIST: file already exists, link "),
        "{}",
        error.message
    );
    assert_eq!(std::fs::read_to_string(&raced).unwrap(), "theirs");

    // Failure and cancellation.
    let failing: Step<'_> = Box::new(|_| Err(whmm_automation::AutomationError::invalid("no")));
    publish(&context, &space.path("out/c.txt"), false, &[], failing).unwrap_err();
    let token = context.cancel.clone();
    let cancelling: Step<'_> = Box::new(move |_: &Path| {
        token.cancel();
        Ok(())
    });
    let error = publish(&context, &space.path("out/d.txt"), false, &[], cancelling).unwrap_err();
    assert_eq!(error.code, Code::Cancelled);
    assert_eq!(names(&folder), ["a.txt", "b.txt"]);
}

#[test]
fn packed_paths_and_containment() {
    assert_eq!(
        normalize_internal_pack_path("a//b/./c ").unwrap(),
        "a\\b\\c"
    );
    for bad in ["", "/a", "\\a", "C:a", "a/../b"] {
        assert_eq!(
            normalize_internal_pack_path(bad).unwrap_err().code,
            Code::InvalidArgument,
            "{bad}"
        );
    }
    assert!(contains_path("/a/b", "/a/b") && contains_path("/a/b", "/a/b/c"));
    assert!(!contains_path("/a/b", "/a/bc") && !contains_path("/a/b", "/a"));
}
