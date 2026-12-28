//! Runs the documents of `tests/cases`. `scripts/compare_tex_bibtex.py --record` has
//! written what BibTeX makes of them.

use std::path::Path;
use std::sync::Arc;

use tex_bibtex::{Options, Output, Severity, run};

fn folder() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases")
}

fn check(name: &str) -> Output {
    let load = |name: &str| std::fs::read(folder().join(name)).ok();
    let output = run(name, &Options::default(), &mut |name, _| {
        load(name).map(Arc::from)
    });
    let expected = load(&format!("{name}.bbl")).expect("there should be a recorded .bbl file");
    assert_eq!(lossy(&output.bbl), lossy(&expected));
    assert!(output.bbl == expected);
    let expected = load(&format!("{name}.blg")).expect("there should be a recorded .blg file");
    let banner = output.blg.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    assert_eq!(lossy(&output.blg[banner..]), lossy(&expected));
    output
}

fn lossy(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

#[test]
fn functions_of_the_style_language() {
    let output = check("functions");
    assert_eq!(output.status(), 2);
}

#[test]
fn strange_texts() {
    check("texts");
}

#[test]
fn a_style_with_sorted_labels() {
    let output = check("labels");
    assert_eq!(output.worst, Some(Severity::Warning));
    let reads: Vec<&str> = output.reads.iter().map(|read| &read.name[..]).collect();
    assert_eq!(
        reads,
        [
            "labels.aux",
            "labels-chapter.aux",
            "labels.bst",
            "labels.bib",
            "labels-more.bib"
        ]
    );
}

#[test]
fn broken_citations_and_databases() {
    let output = check("broken");
    assert_eq!(output.status(), 2);
    let message = &output.messages[0];
    assert_eq!(message.text, "No \"}\"");
    assert_eq!(message.file.as_deref(), Some("broken.aux"));
    assert_eq!(message.line, Some(2));
}

#[test]
fn mistakes_in_a_style() {
    check("mistakes");
}

#[test]
fn unfinished_functions() {
    check("unfinished");
}

#[test]
fn a_parent_needs_two_children_to_be_listed() {
    let load = |name: &str| std::fs::read(folder().join(name)).ok();
    let options = Options {
        min_crossrefs: 3,
        ..Options::default()
    };
    let output = run("labels", &options, &mut |name, _| load(name).map(Arc::from));
    let text = lossy(&output.bbl);
    // Without the parent, its fields stay but the reference to it is gone.
    assert!(!text.contains("{proc}"));
    assert!(text.contains("\\newblock In Example Conference, pages~1--10.\n"));
}
